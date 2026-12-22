//! Native GDI+ primitives; system DLL only. Never spins a renderer while hidden.
use super::{HDC, RECT};
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::OnceLock;
type Obj = *mut c_void;
#[repr(C)]
struct Startup {
    version: u32,
    callback: Obj,
    no_bg: i32,
    no_external: i32,
}
#[repr(C)]
struct Point {
    x: f32,
    y: f32,
}
#[link(name = "gdiplus.dll", kind = "raw-dylib")]
extern "system" {
    fn GdiplusStartup(token: *mut usize, input: *const Startup, output: Obj) -> i32;
    fn GdipCreateFromHDC(dc: HDC, out: *mut Obj) -> i32;
    fn GdipDeleteGraphics(g: Obj) -> i32;
    fn GdipSetSmoothingMode(g: Obj, mode: i32) -> i32;
    fn GdipCreateLineBrush(
        a: *const Point,
        b: *const Point,
        c: u32,
        d: u32,
        wrap: i32,
        out: *mut Obj,
    ) -> i32;
    fn GdipCreateSolidFill(col: u32, out: *mut Obj) -> i32;
    fn GdipDeleteBrush(b: Obj) -> i32;
    fn GdipCreatePen2(b: Obj, width: f32, unit: i32, out: *mut Obj) -> i32;
    fn GdipDeletePen(p: Obj) -> i32;
    fn GdipCreatePath(mode: i32, out: *mut Obj) -> i32;
    fn GdipAddPathArc(p: Obj, x: f32, y: f32, w: f32, h: f32, start: f32, sweep: f32) -> i32;
    fn GdipClosePathFigure(p: Obj) -> i32;
    fn GdipDrawPath(g: Obj, pen: Obj, p: Obj) -> i32;
    fn GdipFillPath(g: Obj, brush: Obj, p: Obj) -> i32;
    fn GdipDeletePath(p: Obj) -> i32;
    fn GdipDrawLines(g: Obj, p: Obj, points: *const Point, count: i32) -> i32;
    fn GdipFillEllipse(g: Obj, b: Obj, x: f32, y: f32, w: f32, h: f32) -> i32;
}
pub const A: u32 = 0xffc265ff;
pub const B: u32 = 0xff4b9bff;
pub const PINK: u32 = 0xffff735f;
pub const GOLD: u32 = 0xffffb16d;
pub struct Art(Obj);
impl Drop for Art {
    fn drop(&mut self) {
        unsafe {
            GdipDeleteGraphics(self.0);
        }
    }
}
struct Brush(Obj);
impl Drop for Brush {
    fn drop(&mut self) {
        unsafe {
            GdipDeleteBrush(self.0);
        }
    }
}
struct Pen(Obj);
impl Drop for Pen {
    fn drop(&mut self) {
        unsafe {
            GdipDeletePen(self.0);
        }
    }
}
struct Path(Obj);
impl Drop for Path {
    fn drop(&mut self) {
        unsafe {
            GdipDeletePath(self.0);
        }
    }
}
unsafe fn tone(x: f32, right: f32, a: u32, b: u32) -> Option<Brush> {
    let mut out = null_mut();
    let status = if a == b || right <= x {
        GdipCreateSolidFill(a, &mut out)
    } else {
        GdipCreateLineBrush(
            &Point { x, y: 0. },
            &Point { x: right, y: 0. },
            a,
            b,
            0,
            &mut out,
        )
    };
    (status == 0 && !out.is_null()).then(|| Brush(out))
}
unsafe fn pen(b: &Brush, width: f32) -> Option<Pen> {
    let mut out = null_mut();
    (GdipCreatePen2(b.0, width, 2, &mut out) == 0 && !out.is_null()).then(|| Pen(out))
}
impl Art {
    pub unsafe fn new(dc: HDC) -> Option<Self> {
        static READY: OnceLock<bool> = OnceLock::new();
        if !*READY.get_or_init(|| {
            let mut token = 0;
            GdiplusStartup(
                &mut token,
                &Startup {
                    version: 1,
                    callback: null_mut(),
                    no_bg: 0,
                    no_external: 1,
                },
                null_mut(),
            ) == 0
        }) {
            return None;
        }
        let mut g = null_mut();
        if GdipCreateFromHDC(dc, &mut g) != 0 || g.is_null() {
            return None;
        }
        GdipSetSmoothingMode(g, 4);
        Some(Self(g))
    }
    pub unsafe fn pill(
        &self,
        r: RECT,
        rad: f32,
        fill: (u32, u32),
        stroke: Option<(u32, u32, f32)>,
    ) {
        let x = r.left as f32 + 0.5;
        let y = r.top as f32 + 0.5;
        let w = (r.right - r.left - 1).max(1) as f32;
        let h = (r.bottom - r.top - 1).max(1) as f32;
        let z = (rad * 2.).min(w).min(h).max(0.1);
        let mut pp = null_mut();
        if GdipCreatePath(0, &mut pp) != 0 {
            return;
        }
        let p = Path(pp);
        for (xx, yy, rot) in [
            (x, y, 180.),
            (x + w - z, y, 270.),
            (x + w - z, y + h - z, 0.),
            (x, y + h - z, 90.),
        ] {
            GdipAddPathArc(p.0, xx, yy, z, z, rot, 90.);
        }
        GdipClosePathFigure(p.0);
        if fill.0 >> 24 > 0 {
            if let Some(b) = tone(x, x + w, fill.0, fill.1) {
                GdipFillPath(self.0, b.0, p.0);
            }
        }
        if let Some((a, b, weight)) = stroke {
            if let Some(brush) = tone(x, x + w, a, b) {
                if let Some(pen) = pen(&brush, weight) {
                    GdipDrawPath(self.0, pen.0, p.0);
                }
            }
        }
    }
    pub unsafe fn face(&self, r: RECT, mood: u8, blink: bool, scale: f32) {
        let (a, b) = match mood {
            3 => (PINK, GOLD),
            2 => (0xffc48bff, 0xff6a89ff),
            _ => (A, B),
        };
        self.pill(
            r,
            (r.bottom - r.top) as f32 / 2.,
            (0xff171021, 0xff0a121f),
            Some((a, b, 2. * scale)),
        );
        let x = r.left as f32;
        let y = r.top as f32;
        let w = (r.right - r.left) as f32;
        let h = (r.bottom - r.top) as f32;
        let Some(dots) = tone(
            x,
            x + w,
            if mood == 3 { PINK } else { 0xffe7acff },
            if mood == 3 { GOLD } else { 0xffaea9ff },
        ) else {
            return;
        };
        let dot = |xx: f32, yy: f32, rr: f32| {
            let radius = rr * scale;
            GdipFillEllipse(
                self.0,
                dots.0,
                x + xx * w - radius,
                y + yy * h - radius,
                2. * radius,
                2. * radius,
            );
        };
        for (eye, center) in [0.30f32, 0.70].iter().enumerate() {
            for n in 0..7 {
                let f = n as f32 / 6.;
                let arc = (f * std::f32::consts::PI).sin();
                let yy = if blink {
                    0.50
                } else {
                    match mood {
                        3 => 0.40 + if eye == 0 { f * 0.13 } else { (1. - f) * 0.13 },
                        2 => 0.51 - arc * 0.15,
                        1 => 0.46 + arc * 0.055,
                        _ => 0.50 - arc * 0.12,
                    }
                };
                dot(*center + (f - 0.5) * 0.17, yy, 2.1);
            }
        }
        for n in 0..5 {
            let t = n as f32 / 4.;
            let arc = (t * std::f32::consts::PI).sin();
            dot(
                0.455 + t * 0.09,
                match mood {
                    3 => 0.67 - arc * 0.06,
                    2 => 0.65,
                    1 => 0.63 + arc * 0.02,
                    _ => 0.62 + arc * 0.052,
                },
                1.7,
            );
        }
    }
    pub unsafe fn wave(&self, r: RECT, mood: u8, scale: f32) {
        let x = r.left as f32;
        let y = (r.top + r.bottom) as f32 / 2.;
        let w = (r.right - r.left) as f32;
        if w <= 2. {
            return;
        }
        let (a, b) = if mood == 3 { (PINK, GOLD) } else { (A, B) };
        let amp = ((r.bottom - r.top) as f32)
            * match mood {
                1 => 0.10,
                2 | 3 => 0.30,
                _ => 0.22,
            };
        let pts = (0..=96)
            .map(|i| {
                let t = i as f32 / 96.;
                Point {
                    x: x + w * t,
                    y: y + amp
                        * (t * std::f32::consts::PI).sin()
                        * (t * std::f32::consts::TAU * 1.35).sin(),
                }
            })
            .collect::<Vec<_>>();
        for (alpha, width) in [(0x0au32, 10.), (0x18, 5.), (0xff, 1.8)] {
            if let Some(brush) = tone(
                x,
                x + w,
                (a & 0xffffff) | (alpha << 24),
                (b & 0xffffff) | (alpha << 24),
            ) {
                if let Some(p) = pen(&brush, width * scale) {
                    GdipDrawLines(self.0, p.0, pts.as_ptr(), pts.len() as i32);
                }
            }
        }
    }
}
