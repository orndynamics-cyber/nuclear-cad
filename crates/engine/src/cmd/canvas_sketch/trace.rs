//! The tracing behind Canvas to Sketch: an image (at working resolution) becomes outlines or
//! centre lines, as lines and cubic Béziers in image coordinates (pixels, y down, the image's
//! top-left corner at 0, 0).
//!
//! Four ways to read a picture, and Auto to choose between the first two:
//! - Filled shapes (`outline`): the drawing is told from the background by a threshold (Otsu,
//!   or the sensitivity given) and its outlines are found with interpolated marching squares.
//!   Holes stay holes. Right for logos, silhouettes and filled parts.
//! - Line drawing (`centerline`): the same split, then the strokes are thinned to one pixel
//!   (Zhang–Suen) and followed as chains, so a pen stroke becomes one curve rather than the two
//!   sides of it. Right for sketches, blueprints and outlines drawn with a pen.
//! - Edges (`edges`): where brightness changes fastest (Sobel), thinned and followed the same
//!   way. Right for photographs of a part, where nothing is black or white.
//! - Uneven light (`adaptive`): each pixel against the brightness around it, then outlined as
//!   filled shapes. Right for photos of paper drawings with shadows or a gradient.
//!
//! Sensitivity (0…1) is how readily a pixel counts as drawing: higher finds fainter lines.

use solidcraft_geom::Vec2;

/// Largest working resolution (pixels on the long side).
pub const MAX_DETAIL: u32 = 2048;
/// Smallest working resolution.
pub const MIN_DETAIL: u32 = 128;
/// Default working resolution.
pub const DEFAULT_DETAIL: u32 = 512;
/// The most curves a trace keeps.
const MAX_CURVES: usize = 2000;

/// How a picture is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Method {
    Auto,
    Outline,
    Centerline,
    Edges,
    Adaptive,
}

impl Method {
    pub const ALL: [Method; 5] = [Method::Auto, Method::Outline, Method::Centerline, Method::Edges, Method::Adaptive];

    pub fn name(self) -> &'static str {
        match self {
            Method::Auto => "auto",
            Method::Outline => "outline",
            Method::Centerline => "centerline",
            Method::Edges => "edges",
            Method::Adaptive => "adaptive",
        }
    }

    pub fn parse(s: &str) -> Option<Method> {
        Method::ALL.into_iter().find(|m| m.name().eq_ignore_ascii_case(s.trim())).or(match s.trim() {
            "fill" | "filled" | "shapes" => Some(Method::Outline),
            "centreline" | "lines" | "line" | "drawing" => Some(Method::Centerline),
            "edge" | "photo" => Some(Method::Edges),
            "local" | "uneven" => Some(Method::Adaptive),
            _ => None,
        })
    }
}

/// The choices a trace is made with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TraceOptions {
    pub method: Method,
    /// 0…1: how readily a pixel counts as drawing. None: chosen from the picture.
    pub sensitivity: Option<f64>,
    /// Blur radius in working pixels (0…4): smooths ragged edges and noise.
    pub smoothing: usize,
    /// Spots and strokes smaller than this share of the picture's area are left out (0…0.05).
    pub min_size: f64,
    /// Light drawing on a dark background. None: from the picture's border.
    pub invert: Option<bool>,
    /// Working resolution, pixels on the long side.
    pub detail: u32,
}

impl Default for TraceOptions {
    fn default() -> Self {
        TraceOptions { method: Method::Auto, sensitivity: None, smoothing: 1, min_size: 0.0004, invert: None, detail: DEFAULT_DETAIL }
    }
}

impl TraceOptions {
    /// Reads `method`, `sensitivity`, `smoothing`, `min_size`, `invert` and `detail`.
    pub fn from_params(p: &serde_json::Value) -> Result<TraceOptions, String> {
        let mut o = TraceOptions::default();
        if let Some(m) = p.get("method").filter(|v| !v.is_null()) {
            let s = m.as_str().ok_or("`method` must be a name")?;
            o.method = Method::parse(s).ok_or_else(|| format!("`method` must be one of auto, outline, centerline, edges, adaptive (not `{s}`)"))?;
        }
        if let Some(v) = p.get("sensitivity").filter(|v| !v.is_null()) {
            let s = v.as_f64().filter(|s| s.is_finite()).ok_or("`sensitivity` must be a number from 0 to 1")?;
            // 0…100 reads as a percentage.
            let s = if s > 1.0 { s / 100.0 } else { s };
            o.sensitivity = Some(s.clamp(0.0, 1.0));
        }
        if let Some(v) = p.get("smoothing").filter(|v| !v.is_null()) {
            let s = v.as_f64().filter(|s| s.is_finite()).ok_or("`smoothing` must be a number from 0 to 4")?;
            o.smoothing = s.round().clamp(0.0, 4.0) as usize;
        }
        if let Some(v) = p.get("min_size").filter(|v| !v.is_null()) {
            let s = v.as_f64().filter(|s| s.is_finite()).ok_or("`min_size` must be a number from 0 to 0.05")?;
            o.min_size = s.clamp(0.0, 0.05);
        }
        if let Some(v) = p.get("invert").filter(|v| !v.is_null()) {
            o.invert = Some(v.as_bool().ok_or("`invert` must be true or false")?);
        }
        if let Some(v) = p.get("detail").filter(|v| !v.is_null()) {
            let d = v.as_f64().filter(|s| s.is_finite()).ok_or("`detail` must be a pixel count")?;
            o.detail = (d.round().clamp(f64::from(MIN_DETAIL), f64::from(MAX_DETAIL))) as u32;
        }
        Ok(o)
    }
}

/// A picture ready to trace: ink (0 paper … 1 drawing, before any inversion) at working
/// resolution, row-major.
#[derive(Clone, Debug)]
pub struct Prepared {
    pub w: usize,
    pub h: usize,
    pub ink: Vec<f64>,
    /// Is the border mostly dark (a light drawing on a dark background)?
    pub dark_border: bool,
}

impl Prepared {
    /// From decoded RGBA pixels, reduced to `detail` pixels on the long side.
    pub fn from_rgba(img: &image::RgbaImage, detail: u32) -> Option<Prepared> {
        let (iw, ih) = img.dimensions();
        if iw == 0 || ih == 0 {
            return None;
        }
        let detail = detail.clamp(MIN_DETAIL, MAX_DETAIL);
        let k = (f64::from(detail) / f64::from(iw.max(ih))).min(1.0);
        let (w, h) = (((f64::from(iw) * k).round() as u32).max(1), ((f64::from(ih) * k).round() as u32).max(1));
        let small;
        let img = if k < 1.0 {
            small = image::imageops::resize(img, w, h, image::imageops::FilterType::Triangle);
            &small
        } else {
            img
        };
        let ink: Vec<f64> = img
            .pixels()
            .map(|px| {
                let [r, g, b, a] = px.0;
                let a = f64::from(a) / 255.0;
                // Transparent counts as white paper.
                let lum = (0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b)) / 255.0 * a + (1.0 - a);
                1.0 - lum
            })
            .collect();
        let (w, h) = (w as usize, h as usize);
        let mut border = Vec::new();
        for x in 0..w {
            border.extend([ink.get(x), ink.get((h - 1) * w + x)]);
        }
        for y in 0..h {
            border.extend([ink.get(y * w), ink.get(y * w + w - 1)]);
        }
        let border: Vec<f64> = border.into_iter().flatten().copied().collect();
        let dark_border = !border.is_empty() && border.iter().sum::<f64>() / border.len() as f64 > 0.5;
        // Even out the light: the paper (bright, or dark under a light drawing) as one level.
        let mut paper: Vec<f64> = ink.iter().map(|v| if dark_border { *v } else { 1.0 - v }).collect();
        flatten_light(&mut paper, w, h);
        let ink = paper.iter().map(|v| if dark_border { *v } else { 1.0 - v }).collect();
        Some(Prepared { w, h, ink, dark_border })
    }
}

/// Uneven light (a shadow, a gradient, a vignette on a photographed page): the paper's
/// brightness is modelled as a smooth surface and divided out, so one threshold fits the whole
/// picture. The surface is a quadratic fitted to the brightest tenth of each of 8 × 8 tiles
/// (where the paper shows), leaving out tiles much darker than the fit (all drawing). A picture
/// lit evenly is left as it is.
fn flatten_light(paper: &mut [f64], w: usize, h: usize) {
    const TILES: usize = 8;
    if w < TILES * 2 || h < TILES * 2 {
        return;
    }
    let basis = |x: f64, y: f64| -> [f64; 6] {
        let (u, v) = (x / w as f64 - 0.5, y / h as f64 - 0.5);
        [1.0, u, v, u * u, v * v, u * v]
    };
    let mut samples = Vec::with_capacity(TILES * TILES);
    for ty in 0..TILES {
        for tx in 0..TILES {
            let (x0, x1) = (tx * w / TILES, (tx + 1) * w / TILES);
            let (y0, y1) = (ty * h / TILES, (ty + 1) * h / TILES);
            let mut vals: Vec<f64> = (y0..y1).flat_map(|y| (x0..x1).map(move |x| y * w + x)).filter_map(|i| paper.get(i).copied()).collect();
            if vals.is_empty() {
                continue;
            }
            vals.sort_by(f64::total_cmp);
            let p90 = vals.get(vals.len() * 9 / 10).copied().unwrap_or(1.0);
            samples.push((basis((x0 + x1) as f64 / 2.0, (y0 + y1) as f64 / 2.0), p90));
        }
    }
    let mut keep = vec![true; samples.len()];
    let mut coef = None;
    for _ in 0..3 {
        let used: Vec<&([f64; 6], f64)> = samples.iter().zip(&keep).filter(|(_, k)| **k).map(|(s, _)| s).collect();
        if used.len() < 12 {
            return;
        }
        let Some(c) = least_squares(&used) else { return };
        for (k, (b, p)) in keep.iter_mut().zip(&samples) {
            let fit: f64 = b.iter().zip(&c).map(|(x, y)| x * y).sum();
            *k = p - fit > -0.08;
        }
        coef = Some(c);
    }
    let Some(c) = coef else { return };
    let model = |x: f64, y: f64| -> f64 { basis(x, y).iter().zip(&c).map(|(a, b)| a * b).sum::<f64>().clamp(0.05, 1.5) };
    let fits: Vec<f64> = samples.iter().map(|(b, _)| b.iter().zip(&c).map(|(a, b)| a * b).sum::<f64>()).collect();
    let (lo, hi) = fits.iter().fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
    // Evenly lit: nothing to do (and nothing changes for clean pictures).
    if !(hi - lo > 0.05) {
        return;
    }
    for y in 0..h {
        for x in 0..w {
            if let Some(v) = paper.get_mut(y * w + x) {
                *v = (*v / model(x as f64 + 0.5, y as f64 + 0.5)).clamp(0.0, 1.0);
            }
        }
    }
}

/// Least squares for `value ≈ basis · c` (normal equations, Gaussian elimination with pivoting).
#[allow(clippy::needless_range_loop)]
fn least_squares(samples: &[&([f64; 6], f64)]) -> Option<[f64; 6]> {
    let mut a = [[0.0f64; 7]; 6];
    for (b, v) in samples {
        for i in 0..6 {
            for j in 0..6 {
                a[i][j] += b[i] * b[j];
            }
            a[i][6] += b[i] * v;
        }
    }
    for col in 0..6 {
        let pivot = (col..6).max_by(|x, y| a[*x][col].abs().total_cmp(&a[*y][col].abs()))?;
        if a[pivot][col].abs() < 1e-12 {
            return None;
        }
        a.swap(col, pivot);
        for row in 0..6 {
            if row != col {
                let f = a[row][col] / a[col][col];
                for k in col..7 {
                    a[row][k] -= f * a[col][k];
                }
            }
        }
    }
    let mut out = [0.0; 6];
    for (i, o) in out.iter_mut().enumerate() {
        *o = a[i][6] / a[i][i];
    }
    out.iter().all(|v| v.is_finite()).then_some(out)
}

/// A piece of a traced curve, ending at its last point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    Line(Vec2),
    Cubic(Vec2, Vec2, Vec2),
}

impl Seg {
    pub fn end(&self) -> Vec2 {
        match *self {
            Seg::Line(b) | Seg::Cubic(_, _, b) => b,
        }
    }
}

/// One traced curve, from `start` through its segments.
#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    pub start: Vec2,
    pub segs: Vec<Seg>,
    pub closed: bool,
    /// A hole in a filled shape.
    pub hole: bool,
}

impl Curve {
    /// Points along the curve (cubics sampled), for drawing a preview.
    pub fn polyline(&self, per_cubic: usize) -> Vec<Vec2> {
        let mut out = vec![self.start];
        let mut cur = self.start;
        for s in &self.segs {
            match *s {
                Seg::Line(b) => out.push(b),
                Seg::Cubic(c1, c2, b) => {
                    let n = per_cubic.max(1);
                    for k in 1..=n {
                        let t = k as f64 / n as f64;
                        let u = 1.0 - t;
                        out.push(cur * (u * u * u) + c1 * (3.0 * u * u * t) + c2 * (3.0 * u * t * t) + b * (t * t * t));
                    }
                }
            }
            cur = s.end();
        }
        out
    }
}

/// What a trace found.
#[derive(Clone, Debug, PartialEq)]
pub struct Traced {
    /// The method used (Auto resolved).
    pub method: Method,
    /// The sensitivity used (chosen from the picture when none was given).
    pub sensitivity: f64,
    /// Was the picture read as a light drawing on a dark background?
    pub inverted: bool,
    pub curves: Vec<Curve>,
    /// Working size, pixels.
    pub size: [usize; 2],
}

impl Traced {
    pub fn outlines(&self) -> usize {
        self.curves.iter().filter(|c| c.closed && !c.hole).count()
    }
    pub fn holes(&self) -> usize {
        self.curves.iter().filter(|c| c.hole).count()
    }
    pub fn open(&self) -> usize {
        self.curves.iter().filter(|c| !c.closed).count()
    }
}

/// Trace a prepared picture.
pub fn trace(prep: &Prepared, o: &TraceOptions) -> Traced {
    let (w, h) = (prep.w, prep.h);
    let inverted = o.invert.unwrap_or(prep.dark_border);
    let ink: Vec<f64> = if inverted { prep.ink.iter().map(|v| 1.0 - v).collect() } else { prep.ink.clone() };
    let method = if o.method == Method::Auto { auto_method(&ink, w, h) } else { o.method };
    let threshold = |g: &[f64]| o.sensitivity.map_or_else(|| otsu(g), |s| (1.0 - s).clamp(0.02, 0.98));
    let (sensitivity, curves) = match method {
        Method::Edges => {
            let g = blur(&ink, w, h, o.smoothing + 1);
            let mag = sobel(&g, w, h);
            let t = o.sensitivity.map_or_else(|| otsu(&mag).clamp(0.08, 0.9), |s| (1.0 - s).clamp(0.02, 0.98));
            let bin: Vec<bool> = mag.iter().map(|v| *v > t).collect();
            (1.0 - t, centrelines(&bin, w, h, o))
        }
        Method::Centerline => {
            let g = blur(&ink, w, h, o.smoothing);
            let t = threshold(&g);
            let bin: Vec<bool> = g.iter().map(|v| *v > t).collect();
            (1.0 - t, centrelines(&bin, w, h, o))
        }
        Method::Adaptive => {
            let g = blur(&ink, w, h, o.smoothing);
            let r = (w.max(h) / 24).clamp(3, 40);
            let local = blur(&g, w, h, r);
            let s = o.sensitivity.unwrap_or(0.6);
            let c = 0.01 + (1.0 - s) * 0.25;
            let field: Vec<f64> = g.iter().zip(&local).map(|(v, m)| 0.5 + (v - m - c)).collect();
            (s, outlines(&field, w, h, 0.5, o))
        }
        Method::Outline | Method::Auto => {
            let g = blur(&ink, w, h, o.smoothing);
            let t = threshold(&g);
            (1.0 - t, outlines(&g, w, h, t, o))
        }
    };
    Traced { method, sensitivity, inverted, curves, size: [w, h] }
}

/// Thin strokes are a line drawing; anything else is filled shapes. The stroke width is twice
/// the drawing's area over its boundary.
pub fn auto_method(ink: &[f64], w: usize, h: usize) -> Method {
    let g = blur(ink, w, h, 1);
    let t = otsu(&g);
    let on =
        |x: isize, y: isize| x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h && g.get(y as usize * w + x as usize).is_some_and(|v| *v > t);
    let (mut area, mut edge) = (0usize, 0usize);
    for y in 0..h as isize {
        for x in 0..w as isize {
            if on(x, y) {
                area += 1;
                if !(on(x - 1, y) && on(x + 1, y) && on(x, y - 1) && on(x, y + 1)) {
                    edge += 1;
                }
            }
        }
    }
    if area == 0 || edge == 0 {
        return Method::Outline;
    }
    let stroke = 2.0 * area as f64 / edge as f64;
    let share = area as f64 / (w * h) as f64;
    if stroke <= (0.015 * w.max(h) as f64).max(4.0) && share < 0.3 { Method::Centerline } else { Method::Outline }
}

/// The threshold that best splits drawing from background (Otsu), taken halfway between both.
pub fn otsu(ink: &[f64]) -> f64 {
    let mut hist = [0u64; 256];
    for v in ink {
        if let Some(c) = hist.get_mut(((v.clamp(0.0, 1.0) * 255.0) as usize).min(255)) {
            *c += 1;
        }
    }
    let total: u64 = hist.iter().sum();
    let sum_all: f64 = hist.iter().enumerate().map(|(i, c)| i as f64 * *c as f64).sum();
    let (mut w0, mut s0, mut best, mut best_t) = (0u64, 0.0, -1.0, 0.5);
    for (t, c) in hist.iter().enumerate() {
        w0 += c;
        if w0 == 0 {
            continue;
        }
        let w1 = total - w0;
        if w1 == 0 {
            break;
        }
        s0 += t as f64 * *c as f64;
        let (m0, m1) = (s0 / w0 as f64, (sum_all - s0) / w1 as f64);
        let var = w0 as f64 * w1 as f64 * (m0 - m1).powi(2);
        if var > best {
            best = var;
            best_t = (m0 + m1) / 2.0 / 255.0;
        }
    }
    best_t.clamp(0.15, 0.85)
}

/// Box blur of radius `r`, twice over (close to a Gaussian).
pub fn blur(g: &[f64], w: usize, h: usize, r: usize) -> Vec<f64> {
    if r == 0 || w == 0 || h == 0 {
        return g.to_vec();
    }
    let pass = |src: &[f64], n: usize, stride: usize, count: usize, step: usize| -> Vec<f64> {
        let mut out = vec![0.0; src.len()];
        let k = (2 * r + 1) as f64;
        for line in 0..count {
            let at = |i: isize| -> f64 {
                let i = i.clamp(0, n as isize - 1) as usize;
                src.get(line * step + i * stride).copied().unwrap_or(0.0)
            };
            let mut sum: f64 = (-(r as isize)..=r as isize).map(&at).sum();
            for i in 0..n {
                if let Some(o) = out.get_mut(line * step + i * stride) {
                    *o = sum / k;
                }
                sum += at(i as isize + r as isize + 1) - at(i as isize - r as isize);
            }
        }
        out
    };
    let rows = pass(g, w, 1, h, w);
    pass(&rows, h, w, w, 1)
}

/// Gradient magnitude (Sobel), scaled so the strongest edge is 1.
fn sobel(g: &[f64], w: usize, h: usize) -> Vec<f64> {
    let at = |x: isize, y: isize| -> f64 {
        let (x, y) = (x.clamp(0, w as isize - 1) as usize, y.clamp(0, h as isize - 1) as usize);
        g.get(y * w + x).copied().unwrap_or(0.0)
    };
    let mut m = vec![0.0; w * h];
    for y in 0..h as isize {
        for x in 0..w as isize {
            let gx = at(x + 1, y - 1) + 2.0 * at(x + 1, y) + at(x + 1, y + 1) - at(x - 1, y - 1) - 2.0 * at(x - 1, y) - at(x - 1, y + 1);
            let gy = at(x - 1, y + 1) + 2.0 * at(x, y + 1) + at(x + 1, y + 1) - at(x - 1, y - 1) - 2.0 * at(x, y - 1) - at(x + 1, y - 1);
            if let Some(o) = m.get_mut(y as usize * w + x as usize) {
                *o = (gx * gx + gy * gy).sqrt();
            }
        }
    }
    let top = m.iter().copied().fold(0.0, f64::max);
    if top > 1e-9 {
        m.iter_mut().for_each(|v| *v /= top);
    }
    m
}

// --- Filled shapes ------------------------------------------------------------------------------

struct Loop {
    points: Vec<Vec2>,
    /// How far the original outline strays from each simplified span (px).
    dev: Vec<f64>,
    area: f64,
    depth: usize,
    bbox: [f64; 4],
}

const TOLERANCE: f64 = 1.0;
const CORNER_ANGLE: f64 = 50.0;
const STRAIGHT_MIN: f64 = 0.04;

fn flat() -> f64 {
    (TOLERANCE * 0.35).max(0.3)
}

/// Outlines of the field `g` at `t`, as curves (holes marked).
fn outlines(g: &[f64], w: usize, h: usize, t: f64, o: &TraceOptions) -> Vec<Curve> {
    // A one-pixel empty frame closes every outline.
    let (pw, ph) = (w + 2, h + 2);
    let mut v = vec![f64::MIN; pw * ph];
    for y in 0..h {
        for x in 0..w {
            if let (Some(d), Some(s)) = (v.get_mut((y + 1) * pw + x + 1), g.get(y * w + x)) {
                *d = *s;
            }
        }
    }
    // The frame sits just below the threshold, so interpolation does not pull edges outward.
    v.iter_mut().for_each(|x| {
        if *x == f64::MIN {
            *x = t.min(0.0) - 1e-3;
        }
    });
    let raw = contours(&v, pw, ph, t);
    let min_area = (o.min_size * (w * h) as f64).max(1.0);
    let margin = o.smoothing as f64 + 2.0;
    let mut loops = Vec::new();
    for pts in raw {
        let pts: Vec<Vec2> = pts.into_iter().map(|q| Vec2::new(q.x - 0.5, q.y - 0.5)).collect();
        if area(&pts).abs() < min_area {
            continue;
        }
        let (simp, dev, lines) = simplify_closed(&pts, TOLERANCE, margin);
        let simp = sharpen(&simp, &dev, &lines, flat(), margin + 1.0);
        let a = area(&simp);
        if simp.len() < 3 || a.abs() < 1.0 {
            continue;
        }
        let bbox = bounds(&simp);
        loops.push(Loop { points: simp, dev, area: a, depth: 0, bbox });
        if loops.len() >= MAX_CURVES {
            break;
        }
    }
    // Nesting depth: how many larger outlines contain it (even: filled, odd: a hole).
    let depths: Vec<usize> = loops
        .iter()
        .enumerate()
        .map(|(i, li)| {
            let q = li.points.first().copied().unwrap_or_default();
            loops
                .iter()
                .enumerate()
                .filter(|(j, lj)| {
                    *j != i
                        && lj.area.abs() > li.area.abs()
                        && q.x >= lj.bbox[0]
                        && q.x <= lj.bbox[2]
                        && q.y >= lj.bbox[1]
                        && q.y <= lj.bbox[3]
                        && inside(q, &lj.points)
                })
                .count()
        })
        .collect();
    for (l, d) in loops.iter_mut().zip(depths) {
        l.depth = d;
    }
    let straight = STRAIGHT_MIN * w.max(h) as f64;
    loops
        .iter()
        .map(|l| Curve {
            start: l.points.first().copied().unwrap_or_default(),
            segs: closed_segments(l, straight),
            closed: true,
            hole: l.depth % 2 == 1,
        })
        .collect()
}

fn bounds(p: &[Vec2]) -> [f64; 4] {
    let xs = p.iter().map(|q| q.x);
    let ys = p.iter().map(|q| q.y);
    [xs.clone().fold(f64::MAX, f64::min), ys.clone().fold(f64::MAX, f64::min), xs.fold(f64::MIN, f64::max), ys.fold(f64::MIN, f64::max)]
}

/// Interpolated marching squares: closed outlines at `t`, in grid coordinates.
fn contours(v: &[f64], w: usize, h: usize, t: f64) -> Vec<Vec<Vec2>> {
    use std::collections::HashMap;
    let at = |x: usize, y: usize| v.get(y * w + x).copied().unwrap_or(0.0);
    let frac = |a: f64, b: f64| if (b - a).abs() < 1e-12 { 0.5 } else { ((t - a) / (b - a)).clamp(0.0, 1.0) };
    let mut adj: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut pos: HashMap<usize, Vec2> = HashMap::new();
    for y in 0..h.saturating_sub(1) {
        for x in 0..w.saturating_sub(1) {
            let (a, b, c, d) = (at(x, y), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1));
            let idx = (usize::from(a > t) << 3) | (usize::from(b > t) << 2) | (usize::from(c > t) << 1) | usize::from(d > t);
            let centre = (a + b + c + d) / 4.0 > t;
            // Edges: 0 top, 1 right, 2 bottom, 3 left.
            let segs: &[(u8, u8)] = match idx {
                1 | 14 => &[(3, 2)],
                2 | 13 => &[(2, 1)],
                3 | 12 => &[(3, 1)],
                4 | 11 => &[(0, 1)],
                6 | 9 => &[(0, 2)],
                7 | 8 => &[(0, 3)],
                5 if centre => &[(0, 3), (2, 1)],
                5 => &[(0, 1), (3, 2)],
                10 if centre => &[(0, 1), (3, 2)],
                10 => &[(0, 3), (2, 1)],
                _ => &[],
            };
            for &(e1, e2) in segs {
                let mut keys = [0usize; 2];
                for (slot, e) in keys.iter_mut().zip([e1, e2]) {
                    let (k, p) = match e {
                        0 => ((y * w + x) * 2, Vec2::new(x as f64 + frac(a, b), y as f64)),
                        2 => (((y + 1) * w + x) * 2, Vec2::new(x as f64 + frac(d, c), (y + 1) as f64)),
                        3 => ((y * w + x) * 2 + 1, Vec2::new(x as f64, y as f64 + frac(a, d))),
                        _ => ((y * w + x + 1) * 2 + 1, Vec2::new((x + 1) as f64, y as f64 + frac(b, c))),
                    };
                    pos.entry(k).or_insert(p);
                    *slot = k;
                }
                adj.entry(keys[0]).or_default().push(keys[1]);
                adj.entry(keys[1]).or_default().push(keys[0]);
            }
        }
    }
    let mut keys: Vec<usize> = adj.keys().copied().collect();
    keys.sort_unstable();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for start in keys {
        if !seen.insert(start) {
            continue;
        }
        let mut lp = vec![start];
        let (mut prev, mut cur) = (usize::MAX, start);
        for _ in 0..adj.len() + 1 {
            let Some(n) = adj.get(&cur) else { break };
            let next = match (n.first(), n.get(1)) {
                (Some(&a), Some(&b)) => {
                    if a != prev {
                        a
                    } else {
                        b
                    }
                }
                (Some(&a), None) => a,
                _ => break,
            };
            if next == start || !seen.insert(next) {
                break;
            }
            lp.push(next);
            (prev, cur) = (cur, next);
        }
        if lp.len() >= 3 {
            out.push(lp.iter().filter_map(|k| pos.get(k).copied()).collect());
        }
    }
    out
}

fn area(p: &[Vec2]) -> f64 {
    let n = p.len();
    (0..n)
        .map(|i| {
            let (a, b) = (p[i], p[(i + 1) % n]);
            a.x * b.y - b.x * a.y
        })
        .sum::<f64>()
        / 2.0
}

fn inside(q: Vec2, p: &[Vec2]) -> bool {
    let n = p.len();
    let mut c = false;
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (a, b) = (p[i], p[j % n]);
        if (a.y > q.y) != (b.y > q.y) && q.x < (b.x - a.x) * (q.y - a.y) / (b.y - a.y) + a.x {
            c = !c;
        }
        j = i;
    }
    c
}

fn seg_dist(q: Vec2, a: Vec2, b: Vec2) -> f64 {
    let d = b - a;
    let l2 = d.x * d.x + d.y * d.y;
    if l2 == 0.0 {
        return q.dist(a);
    }
    let u = (((q.x - a.x) * d.x + (q.y - a.y) * d.y) / l2).clamp(0.0, 1.0);
    q.dist(a + d * u)
}

/// Douglas–Peucker on an open chain: the indices kept.
fn dp_open(p: &[Vec2], eps: f64) -> Vec<usize> {
    let n = p.len();
    if n < 3 {
        return (0..n).collect();
    }
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut stack = vec![(0, n - 1)];
    while let Some((i, j)) = stack.pop() {
        let (mut best, mut bi) = (-1.0, 0);
        for k in i + 1..j {
            let d = seg_dist(p[k], p[i], p[j]);
            if d > best {
                best = d;
                bi = k;
            }
        }
        if best > eps && bi > 0 {
            keep[bi] = true;
            stack.push((i, bi));
            stack.push((bi, j));
        }
    }
    keep.iter().enumerate().filter(|(_, k)| **k).map(|(i, _)| i).collect()
}

type Line2 = Option<(Vec2, Vec2)>;

/// Simplified closed outline, with each span's straightness (the original samples away from
/// its ends against the line through the first and last of them) and that line.
fn simplify_closed(p: &[Vec2], eps: f64, margin: f64) -> (Vec<Vec2>, Vec<f64>, Vec<Line2>) {
    let n = p.len();
    if n < 5 {
        return (p.to_vec(), vec![f64::INFINITY; n], vec![None; n]);
    }
    let p0 = p[0];
    let far = (0..n).max_by(|a, b| p[*a].dist(p0).total_cmp(&p[*b].dist(p0))).unwrap_or(0);
    let a = dp_open(&p[..=far], eps);
    let mut tail = p[far..].to_vec();
    tail.push(p0);
    let b: Vec<usize> = dp_open(&tail, eps).into_iter().map(|i| far + i).collect();
    let mut idx: Vec<usize> = a[..a.len().saturating_sub(1)].iter().chain(&b[..b.len().saturating_sub(1)]).copied().collect();
    idx.dedup_by(|x, y| p[*x % n].dist(p[*y % n]) < 1e-6);
    if idx.len() > 1 && p[idx[0] % n].dist(p[idx[idx.len() - 1] % n]) < 1e-6 {
        idx.pop();
    }
    let m = idx.len();
    let mut dev = Vec::with_capacity(m);
    let mut lines = Vec::with_capacity(m);
    for k in 0..m {
        let (i, j) = (idx[k] % n, idx[(k + 1) % m] % n);
        let (a, b) = (p[i], p[j]);
        let span: Vec<usize> = if j > i { (i + 1..j).collect() } else { (i + 1..n).chain(0..j).collect() };
        let inner: Vec<Vec2> = span.iter().map(|q| p[*q]).filter(|q| q.dist(a).min(q.dist(b)) > margin).collect();
        match (inner.first(), inner.last()) {
            (Some(&s), Some(&e)) if inner.len() >= 2 && s.dist(e) > 1.0 => {
                let d = e - s;
                let len = (d.x * d.x + d.y * d.y).sqrt();
                dev.push(inner.iter().map(|r| ((r.x - s.x) * d.y - (r.y - s.y) * d.x).abs() / len).fold(0.0, f64::max));
                lines.push(Some((s, e)));
            }
            _ => {
                dev.push(f64::INFINITY);
                lines.push(None);
            }
        }
    }
    (idx.iter().map(|i| p[*i % n]).collect(), dev, lines)
}

fn intersect((p1, p2): (Vec2, Vec2), (p3, p4): (Vec2, Vec2)) -> Option<Vec2> {
    let d = (p1.x - p2.x) * (p3.y - p4.y) - (p1.y - p2.y) * (p3.x - p4.x);
    if d.abs() < 1e-9 {
        return None;
    }
    let a = p1.x * p2.y - p1.y * p2.x;
    let b = p3.x * p4.y - p3.y * p4.x;
    Some(Vec2::new((a * (p3.x - p4.x) - (p1.x - p2.x) * b) / d, (a * (p3.y - p4.y) - (p1.y - p2.y) * b) / d))
}

/// A corner between two straight spans moves to where their lines meet (blur rounds it).
fn sharpen(p: &[Vec2], dev: &[f64], lines: &[Line2], flat: f64, reach: f64) -> Vec<Vec2> {
    let n = p.len();
    let mut out = p.to_vec();
    for i in 0..n {
        let a = (i + n - 1) % n;
        if let (Some(&da), Some(&di), Some(Some(la)), Some(Some(li))) = (dev.get(a), dev.get(i), lines.get(a), lines.get(i))
            && da <= flat
            && di <= flat
            && let Some(q) = intersect(*la, *li)
            && q.dist(p[i]) <= reach
        {
            out[i] = q;
        }
    }
    out
}

fn unit(v: Vec2) -> Vec2 {
    let l = (v.x * v.x + v.y * v.y).sqrt();
    if l > 0.0 { v * (1.0 / l) } else { Vec2::ZERO }
}

fn turn_deg(u: Vec2, v: Vec2) -> f64 {
    (u.x * v.y - u.y * v.x).atan2(u.x * v.x + u.y * v.y).abs().to_degrees()
}

/// A closed outline as lines (long straight spans) and cubic Béziers through the other
/// vertices, G1 where they meet a line or each other, kinked at sharp corners.
fn closed_segments(l: &Loop, straight: f64) -> Vec<Seg> {
    let p = &l.points;
    let n = p.len();
    let len: Vec<f64> = (0..n).map(|i| p[(i + 1) % n].dist(p[i])).collect();
    let fl = flat();
    let line: Vec<bool> = (0..n).map(|i| len[i] >= straight && l.dev.get(i).is_none_or(|d| *d <= fl)).collect();
    let sharp: Vec<bool> = (0..n).map(|i| turn_deg(p[i] - p[(i + n - 1) % n], p[(i + 1) % n] - p[i]) > CORNER_ANGLE).collect();
    // The direction at vertex i for the curve on span `seg` (i or i - 1).
    let tangent = |i: usize, seg: usize| -> Vec2 {
        if sharp[i] {
            return p[(seg + 1) % n] - p[seg];
        }
        let other = if seg == i { (i + n - 1) % n } else { i };
        if line[other] {
            return p[(other + 1) % n] - p[other];
        }
        p[(i + 1) % n] - p[(i + n - 1) % n]
    };
    (0..n)
        .map(|i| {
            let j = (i + 1) % n;
            if line[i] {
                return Seg::Line(p[j]);
            }
            // Handles a third of the span long: no overshoot or loops between unequal spans.
            let k = len[i] / 3.0;
            Seg::Cubic(p[i] + unit(tangent(i, i)) * k, p[j] - unit(tangent(j, i)) * k, p[j])
        })
        .collect()
}

// --- Centre lines -------------------------------------------------------------------------------

/// The 8 neighbours, clockwise from north: (dx, dy).
const RING: [(isize, isize); 8] = [(0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1)];

/// Zhang–Suen thinning of a padded grid (its outer frame stays empty).
fn thin(b: &mut [bool], w: usize, h: usize) {
    if w < 3 || h < 3 {
        return;
    }
    let get = |b: &[bool], i: usize, d: (isize, isize)| -> bool {
        let j = i as isize + d.1 * w as isize + d.0;
        j >= 0 && b.get(j as usize).copied().unwrap_or(false)
    };
    for _ in 0..(w + h) {
        let mut changed = false;
        for step in 0..2 {
            let mut gone = Vec::new();
            for y in 1..h - 1 {
                for x in 1..w - 1 {
                    let i = y * w + x;
                    if !b.get(i).copied().unwrap_or(false) {
                        continue;
                    }
                    let n: [bool; 8] = RING.map(|d| get(b, i, d));
                    let count = n.iter().filter(|v| **v).count();
                    if !(2..=6).contains(&count) {
                        continue;
                    }
                    let transitions = (0..8).filter(|k| !n[*k] && n[(k + 1) % 8]).count();
                    if transitions != 1 {
                        continue;
                    }
                    // P2 north, P4 east, P6 south, P8 west.
                    let (p2, p4, p6, p8) = (n[0], n[2], n[4], n[6]);
                    let keep = if step == 0 { (p2 && p4 && p6) || (p4 && p6 && p8) } else { (p2 && p4 && p8) || (p2 && p6 && p8) };
                    if !keep {
                        gone.push(i);
                    }
                }
            }
            for i in gone {
                if let Some(v) = b.get_mut(i) {
                    *v = false;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    // Staircase corners: a pixel joining only a north/east (etc.) pair that touch each other
    // anyway is dropped, so every line pixel has two neighbours.
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            if !b.get(i).copied().unwrap_or(false) {
                continue;
            }
            let n: [bool; 8] = RING.map(|d| get(b, i, d));
            // (pair a, pair b, the three across): N E | S SW W, E S | W NW N, S W | N NE E, W N | E SE S.
            let stair = [(0, 2, [4, 5, 6]), (2, 4, [6, 7, 0]), (4, 6, [0, 1, 2]), (6, 0, [2, 3, 4])]
                .iter()
                .any(|(a, c, across)| n[*a] && n[*c] && across.iter().all(|k| !n[*k]));
            if stair && let Some(v) = b.get_mut(i) {
                *v = false;
            }
        }
    }
}

/// The drawing's strokes as centre lines: thinned, followed between junctions and ends, short
/// spurs dropped, then simplified into lines and curves.
fn centrelines(bin: &[bool], w: usize, h: usize, o: &TraceOptions) -> Vec<Curve> {
    let (pw, ph) = (w + 2, h + 2);
    let mut b = vec![false; pw * ph];
    for y in 0..h {
        for x in 0..w {
            if let (Some(d), Some(s)) = (b.get_mut((y + 1) * pw + x + 1), bin.get(y * w + x)) {
                *d = *s;
            }
        }
    }
    thin(&mut b, pw, ph);
    let on = |i: isize| i >= 0 && b.get(i as usize).copied().unwrap_or(false);
    let neighbours =
        |i: usize| -> Vec<usize> { RING.iter().map(|d| i as isize + d.1 * pw as isize + d.0).filter(|j| on(*j)).map(|j| j as usize).collect() };
    let degree: Vec<u8> = (0..b.len()).map(|i| if b[i] { neighbours(i).len() as u8 } else { 0 }).collect();
    let is_node = |i: usize| b.get(i).copied().unwrap_or(false) && degree.get(i).is_some_and(|d| *d != 2);
    // Pixel centre in image coordinates (the padding removed).
    let centre = |i: usize| Vec2::new((i % pw) as f64 - 0.5, (i / pw) as f64 - 0.5);
    // Touching node pixels form one node, at their mean.
    let mut cluster = vec![usize::MAX; b.len()];
    let mut clusters: Vec<(Vec2, bool)> = Vec::new();
    for i in 0..b.len() {
        if !is_node(i) || cluster[i] != usize::MAX {
            continue;
        }
        let id = clusters.len();
        let mut stack = vec![i];
        cluster[i] = id;
        let (mut sum, mut count, mut free) = (Vec2::ZERO, 0.0, true);
        while let Some(j) = stack.pop() {
            sum += centre(j);
            count += 1.0;
            free &= degree.get(j).is_some_and(|d| *d <= 1);
            for k in neighbours(j) {
                if is_node(k) && cluster[k] == usize::MAX {
                    cluster[k] = id;
                    stack.push(k);
                }
            }
        }
        clusters.push((sum * (1.0 / count), free));
    }
    let key = |a: usize, b: usize| if a < b { (a, b) } else { (b, a) };
    let mut used = std::collections::HashSet::new();
    // (points, closed, free ends, touches a junction)
    let mut chains: Vec<(Vec<Vec2>, bool, usize, bool)> = Vec::new();
    let node_at = |i: usize| cluster.get(i).and_then(|c| clusters.get(*c));
    for start in 0..b.len() {
        if !is_node(start) {
            continue;
        }
        let Some(&(from, start_free)) = node_at(start) else { continue };
        for first in neighbours(start) {
            if !used.insert(key(start, first)) {
                continue;
            }
            if is_node(first) {
                if cluster[first] != cluster[start]
                    && let Some(&(to, end_free)) = node_at(first)
                {
                    chains.push((vec![from, to], false, usize::from(start_free) + usize::from(end_free), !(start_free && end_free)));
                }
                continue;
            }
            let mut pts = vec![from];
            let (mut prev, mut cur) = (start, first);
            let mut end_free = false;
            for _ in 0..b.len() {
                if is_node(cur) {
                    if let Some(&(to, f)) = node_at(cur) {
                        pts.push(to);
                        end_free = f;
                    }
                    break;
                }
                pts.push(centre(cur));
                let Some(next) = neighbours(cur).into_iter().find(|n| *n != prev && !used.contains(&key(cur, *n))) else { break };
                used.insert(key(cur, next));
                (prev, cur) = (cur, next);
            }
            let free = usize::from(start_free) + usize::from(end_free);
            chains.push((pts, false, free, !(start_free && end_free)));
            if chains.len() > MAX_CURVES * 4 {
                break;
            }
        }
    }
    // Rings with no node: start anywhere and go round.
    for start in 0..b.len() {
        if !b[start] || is_node(start) {
            continue;
        }
        let nb = neighbours(start);
        let Some(&first) = nb.iter().find(|n| !used.contains(&key(start, **n))) else { continue };
        used.insert(key(start, first));
        let mut pts = vec![centre(start)];
        let (mut prev, mut cur) = (start, first);
        for _ in 0..b.len() {
            if cur == start {
                break;
            }
            pts.push(centre(cur));
            let Some(next) = neighbours(cur).into_iter().find(|n| *n != prev && !used.contains(&key(cur, *n))) else { break };
            used.insert(key(cur, next));
            (prev, cur) = (cur, next);
        }
        if pts.len() >= 4 {
            chains.push((pts, true, 0, false));
        }
    }
    let length = |p: &[Vec2]| p.windows(2).map(|s| s[0].dist(s[1])).sum::<f64>();
    let spur = 2.0 * o.smoothing as f64 + 4.0;
    let min_len = (o.min_size * (w * h) as f64).sqrt().max(3.0);
    let straight = STRAIGHT_MIN * w.max(h) as f64;
    let mut out = Vec::new();
    for (pts, closed, free, junction) in chains {
        let l = length(&pts);
        // A short twig off a junction is thinning noise; a short loose piece is a speck.
        if (free == 1 && junction && l < spur) || (!junction && l < min_len) || l < 1.0 {
            continue;
        }
        if closed {
            let (simp, dev, _) = simplify_closed(&pts, TOLERANCE, 1.5);
            if simp.len() < 3 {
                continue;
            }
            let a = area(&simp);
            let lp = Loop { bbox: bounds(&simp), points: simp, dev, area: a, depth: 0 };
            out.push(Curve {
                start: lp.points.first().copied().unwrap_or_default(),
                segs: closed_segments(&lp, straight),
                closed: true,
                hole: false,
            });
        } else {
            let keep = dp_open(&pts, TOLERANCE);
            let simp: Vec<Vec2> = keep.iter().filter_map(|i| pts.get(*i).copied()).collect();
            let dev: Vec<f64> = keep
                .windows(2)
                .map(|s| (s[0] + 1..s[1]).filter_map(|k| pts.get(k)).map(|q| seg_dist(*q, pts[s[0]], pts[s[1]])).fold(0.0, f64::max))
                .collect();
            let start = simp.first().copied().unwrap_or_default();
            let ends_meet = simp.len() > 3 && simp.last().is_some_and(|e| e.dist(start) < 1e-9);
            out.push(Curve { start, segs: open_segments(&simp, &dev), closed: ends_meet, hole: false });
        }
        if out.len() >= MAX_CURVES {
            break;
        }
    }
    out
}

/// An open chain as lines (spans that hardly bend) and cubic Béziers (Catmull–Rom tangents),
/// kinked at sharp corners.
fn open_segments(p: &[Vec2], dev: &[f64]) -> Vec<Seg> {
    let n = p.len();
    if n < 2 {
        return Vec::new();
    }
    let line: Vec<bool> = (0..n - 1).map(|i| n == 2 || dev.get(i).is_none_or(|d| *d <= 0.6)).collect();
    let sharp = |i: usize| i == 0 || i == n - 1 || turn_deg(p[i] - p[i - 1], p[i + 1] - p[i]) > CORNER_ANGLE;
    let tangent = |i: usize, seg: usize| -> Vec2 {
        if sharp(i) {
            return p[seg + 1] - p[seg];
        }
        let other = if seg == i { i - 1 } else { i };
        if line[other] {
            return p[other + 1] - p[other];
        }
        p[i + 1] - p[i - 1]
    };
    (0..n - 1)
        .map(|i| {
            if line[i] {
                return Seg::Line(p[i + 1]);
            }
            let k = p[i + 1].dist(p[i]) / 3.0;
            Seg::Cubic(p[i] + unit(tangent(i, i)) * k, p[i + 1] - unit(tangent(i + 1, i)) * k, p[i + 1])
        })
        .collect()
}
