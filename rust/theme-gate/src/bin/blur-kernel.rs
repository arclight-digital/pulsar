//! blur-kernel: the glass blur's kernel, simulated: glass.js's Kawase pyramid
//! (five-tap down, eight-tap tent up, bilinear taps) run on one bright point.
//! Prints its width (sigma, in half-size texels) and how uneven it is around
//! a circle of that radius: a diamond shows as a high number.
//!
//!     blur-kernel LEVELS OFFSET [SCALE ...]      (scales 1.0 1.333 2.0 by default)
//!
//! (Port of tests/theme-gate/blur_kernel.py, which did it in numpy; the same
//! arithmetic, in the same order, and the same lines.)
use std::process::exit;

/// A square-or-not image of floats, row by row.
#[derive(Clone)]
struct Img {
    h: usize,
    w: usize,
    px: Vec<f64>,
}

impl Img {
    fn zeros(h: usize, w: usize) -> Img {
        Img { h, w, px: vec![0.0; h * w] }
    }
    fn at(&self, y: usize, x: usize) -> f64 {
        self.px[y * self.w + x]
    }
}

/// One bilinear tap, clamped to the edge (numpy's clip, floor and the
/// neighbour one further on, itself clamped).
fn bil(img: &Img, ys: f64, xs: f64) -> f64 {
    let (hh, ww) = (img.h, img.w);
    let ys = ys.clamp(0.0, (hh - 1) as f64);
    let xs = xs.clamp(0.0, (ww - 1) as f64);
    let y0 = ys.floor() as usize;
    let x0 = xs.floor() as usize;
    let y1 = (y0 + 1).min(hh - 1);
    let x1 = (x0 + 1).min(ww - 1);
    let fy = ys - y0 as f64;
    let fx = xs - x0 as f64;
    img.at(y0, x0) * (1.0 - fy) * (1.0 - fx)
        + img.at(y0, x1) * (1.0 - fy) * fx
        + img.at(y1, x0) * fy * (1.0 - fx)
        + img.at(y1, x1) * fy * fx
}

fn down(src: &Img, h: f64) -> Img {
    let (h2, w2) = (src.h / 2, src.w / 2);
    let mut out = Img::zeros(h2, w2);
    for yy in 0..h2 {
        for xx in 0..w2 {
            // texel centres in src
            let cy = (yy as f64 + 0.5) * 2.0 - 0.5;
            let cx = (xx as f64 + 0.5) * 2.0 - 0.5;
            let mut c = bil(src, cy, cx) * 4.0;
            for (dy, dx) in [(-h, -h), (h, h), (-h, h), (h, -h)] {
                c += bil(src, cy + dy, cx + dx);
            }
            out.px[yy * w2 + xx] = c / 8.0;
        }
    }
    out
}

fn up(src: &Img, shape: (usize, usize), h: f64) -> Img {
    let (hh, ww) = shape;
    let (sh, sw) = (src.h as f64, src.w as f64);
    let taps = [
        ((0.0, -2.0 * h), 1.0),
        ((h, -h), 2.0),
        ((2.0 * h, 0.0), 1.0),
        ((h, h), 2.0),
        ((0.0, 2.0 * h), 1.0),
        ((-h, h), 2.0),
        ((-2.0 * h, 0.0), 1.0),
        ((-h, -h), 2.0),
    ];
    let mut out = Img::zeros(hh, ww);
    for yy in 0..hh {
        for xx in 0..ww {
            let cy = (yy as f64 + 0.5) * sh / hh as f64 - 0.5;
            let cx = (xx as f64 + 0.5) * sw / ww as f64 - 0.5;
            let mut c = 0.0;
            for ((dy, dx), w) in taps {
                c += bil(src, cy + dy, cx + dx) * w;
            }
            out.px[yy * ww + xx] = c / 12.0;
        }
    }
    out
}

fn psf(levels: i64, offset: f64, scale: f64) -> Img {
    const N: usize = 512;
    let extra = scale.log2().round_ties_even().max(0.0) as i64;
    let n = levels + extra;
    let off = offset * scale / 2f64.powi(extra as i32);
    let mut img = Img::zeros(N, N);
    img.px[(N / 2) * N + N / 2] = 1.0;
    let mut pyr = vec![img];
    for _ in 0..n.max(0) {
        let next = down(pyr.last().unwrap(), 0.5 * off);
        pyr.push(next);
    }
    let mut cur = pyr.last().unwrap().clone();
    let mut i = n - 1;
    while i >= 0 {
        let p = &pyr[i as usize];
        cur = up(&cur, (p.h, p.w), 0.5 * off);
        i -= 1;
    }
    let total: f64 = cur.px.iter().sum();
    for v in cur.px.iter_mut() {
        *v /= total;
    }
    cur
}

fn measure(p: &Img) -> (f64, f64) {
    let n = p.h;
    let c = (n / 2) as f64;
    let mut moments = Vec::with_capacity(n * n);
    for y in 0..n {
        for x in 0..n {
            let (yy, xx) = (y as f64 - c, x as f64 - c);
            let r = yy.hypot(xx);
            moments.push(p.at(y, x) * r.powi(2));
        }
    }
    let sigma = (moments.iter().sum::<f64>() / 2.0).sqrt();
    // roundness: at radius = sigma, sample 360 angles; spread of values / mean
    let step = (2.0 * std::f64::consts::PI - 0.0) / 360.0;
    let vals: Vec<f64> = (0..360)
        .map(|i| {
            let a = i as f64 * step + 0.0;
            bil(p, c + sigma * a.sin(), c + sigma * a.cos())
        })
        .collect();
    let max = vals.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let min = vals.iter().cloned().fold(f64::INFINITY, f64::min);
    let mean = vals.iter().sum::<f64>() / vals.len() as f64;
    (sigma, (max - min) / mean)
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    let usage = || -> ! {
        eprintln!("usage: blur-kernel LEVELS OFFSET [SCALE ...]");
        exit(2)
    };
    if argv.len() < 3 {
        usage();
    }
    let levels: i64 = argv[1].trim().parse().unwrap_or_else(|_| usage());
    let offset: f64 = argv[2].trim().parse().unwrap_or_else(|_| usage());
    let mut scales: Vec<f64> = argv[3..].iter().map(|v| v.trim().parse().unwrap_or_else(|_| usage())).collect();
    if scales.is_empty() {
        scales = vec![1.0, 1.333, 2.0];
    }
    for sc in scales {
        let (s, a) = measure(&psf(levels, offset, sc));
        println!("levels {levels} offset {offset:?} @{sc:?}x: width {s:5.2}  unevenness {:5.1}%", a * 100.0);
    }
}
