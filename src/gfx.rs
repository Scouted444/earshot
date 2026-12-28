//! A small drawing layer over Direct2D: sizes are in 1/96 inch, so every screen scale looks right.

use earshot_core::Art;
use std::{cell::RefCell, collections::HashMap, ffi::c_void};
use windows::core::{Interface, Result, w};
use windows::Win32::Graphics::{Direct2D::{Common::*, *}, DirectWrite::*, Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, Gdi::*};
use windows::Win32::Foundation::RECT;
use windows_numerics::Vector2;

mod data { include!(concat!(env!("OUT_DIR"), "/art.rs")); }
pub fn frames(a: Art) -> &'static [&'static [u8]] {
    let set = match a { Art::Gen2 => data::A2, Art::Four => data::A4, Art::Pro => data::P3, Art::Max => data::MX, Art::Buds => data::CASE, Art::Phones => data::HEAD };
    if set.is_empty() { data::CASE } else { set }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Col(pub u32, pub f32);
pub const fn rgb(v: u32) -> Col { Col(v, 1.0) }
impl Col { pub fn a(self, a: f32) -> Col { Col(self.0, self.1 * a) } fn d2d(self) -> D2D1_COLOR_F { let f = |s: u32| ((self.0 >> s) & 255) as f32 / 255.0; D2D1_COLOR_F { r: f(16), g: f(8), b: f(0), a: self.1 } } }
pub fn blend(a: Col, b: Col, t: f32) -> Col { let m = |s: u32| { let (x, y) = (((a.0 >> s) & 255) as f32, ((b.0 >> s) & 255) as f32); ((x + (y - x) * t).round() as u32) << s }; Col(m(16) | m(8) | m(0), a.1 + (b.1 - a.1) * t) }

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct R { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }
pub const fn r(x: f32, y: f32, w: f32, h: f32) -> R { R { x, y, w, h } }
impl R { pub fn has(&self, x: f32, y: f32) -> bool { x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h } pub fn grow(self, d: f32) -> R { r(self.x - d, self.y - d, self.w + 2.0 * d, self.h + 2.0 * d) } fn d2d(self) -> D2D_RECT_F { D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h } } }

#[derive(Clone, Copy, PartialEq)]
pub enum Align { Left, Center, Right }
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Weight { Regular, Medium, Bold }

pub struct Surface { pub dc: HDC, bmp: HBITMAP, old: HGDIOBJ, pub bits: *mut u32, pub w: i32, pub h: i32 }
impl Surface {
    pub fn new(w: i32, h: i32) -> Result<Self> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let old = SelectObject(dc, bmp.into());
            Ok(Self { dc, bmp, old, bits: bits as _, w, h })
        }
    }
    #[allow(clippy::mut_from_ref)]
    pub fn pixels(&self) -> &mut [u32] { unsafe { let _ = GdiFlush(); std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) } }
}
impl Drop for Surface { fn drop(&mut self) { unsafe { SelectObject(self.dc, self.old); let _ = DeleteObject(self.bmp.into()); let _ = DeleteDC(self.dc); } } }

pub struct Gfx {
    d2d: ID2D1Factory, dw: IDWriteFactory5, fonts: IDWriteFontCollection1, rt: RefCell<ID2D1DCRenderTarget>, brush: RefCell<ID2D1SolidColorBrush>,
    formats: RefCell<HashMap<(u32, Weight), IDWriteTextFormat>>, bitmaps: RefCell<HashMap<(u8, usize), ID2D1Bitmap>>, round: ID2D1StrokeStyle, _loader: IDWriteInMemoryFontFileLoader,
}
static FONTS: [&[u8]; 3] = [include_bytes!("../assets/fonts/Inter-Regular.ttf"), include_bytes!("../assets/fonts/Inter-Medium.ttf"), include_bytes!("../assets/fonts/Inter-SemiBold.ttf")];

fn target(f: &ID2D1Factory) -> Result<(ID2D1DCRenderTarget, ID2D1SolidColorBrush)> {
    unsafe {
        let p = D2D1_RENDER_TARGET_PROPERTIES { r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT, pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
        let rt = f.CreateDCRenderTarget(&p)?;
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let b = rt.CreateSolidColorBrush(&rgb(0).d2d(), None)?;
        Ok((rt, b))
    }
}
impl Gfx {
    pub fn new() -> Result<Self> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let loader = dw.CreateInMemoryFontFileLoader()?; dw.RegisterFontFileLoader(&loader)?;
            let set = dw.CreateFontSetBuilder()?;
            for f in FONTS { let file = loader.CreateInMemoryFontFileReference(&dw, f.as_ptr() as _, f.len() as u32, None)?; set.AddFontFile(&file)?; }
            let fonts = dw.CreateFontCollectionFromFontSet(&set.CreateFontSet()?)?;
            let (rt, brush) = target(&d2d)?;
            let round = d2d.CreateStrokeStyle(&D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, dashCap: D2D1_CAP_STYLE_ROUND, lineJoin: D2D1_LINE_JOIN_ROUND, miterLimit: 10.0, ..Default::default() }, None)?;
            Ok(Self { d2d, dw, fonts, rt: rt.into(), brush: brush.into(), formats: Default::default(), bitmaps: Default::default(), round, _loader: loader })
        }
    }
    /// Draws one frame into a surface. If the graphics device was lost, sets up again and retries once.
    pub fn draw(&self, s: &Surface, scale: f32, back: Option<Col>, f: impl Fn(&Self)) {
        for _ in 0..2 {
            let ok = unsafe {
                let rt = self.rt.borrow().clone();
                rt.BindDC(s.dc, &RECT { left: 0, top: 0, right: s.w, bottom: s.h }).and_then(|_| {
                    rt.SetDpi(96.0 * scale, 96.0 * scale); rt.BeginDraw(); rt.Clear(Some(&back.unwrap_or(Col(0, 0.0)).d2d())); f(self); rt.EndDraw(None, None)
                })
            };
            if ok.is_ok() { return; }
            self.bitmaps.borrow_mut().clear();
            if let Ok((r, b)) = target(&self.d2d) { *self.rt.borrow_mut() = r; *self.brush.borrow_mut() = b; }
        }
    }
    /// Frees the animation frames, keeping what the settings window needs.
    pub fn trim(&self) { self.bitmaps.borrow_mut().retain(|k, _| k.0 >= 100); }

    fn ink(&self, c: Col) -> ID2D1SolidColorBrush { let b = self.brush.borrow().clone(); unsafe { b.SetColor(&c.d2d()); } b }
    fn rt(&self) -> ID2D1DCRenderTarget { self.rt.borrow().clone() }
    pub fn rect(&self, a: R, rad: f32, c: Col) { unsafe { self.rt().FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: a.d2d(), radiusX: rad, radiusY: rad }, &self.ink(c)) } }
    pub fn outline(&self, a: R, rad: f32, w: f32, c: Col) { unsafe { self.rt().DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: a.d2d(), radiusX: rad, radiusY: rad }, &self.ink(c), w, None) } }
    pub fn dot(&self, x: f32, y: f32, rad: f32, c: Col) { unsafe { self.rt().FillEllipse(&D2D1_ELLIPSE { point: Vector2 { x, y }, radiusX: rad, radiusY: rad }, &self.ink(c)) } }
    pub fn line(&self, a: (f32, f32), b: (f32, f32), w: f32, c: Col) { unsafe { self.rt().DrawLine(Vector2 { x: a.0, y: a.1 }, Vector2 { x: b.0, y: b.1 }, &self.ink(c), w, &self.round) } }

    fn layout(&self, s: &str, w: f32, size: f32, weight: Weight, align: Align, wrap: bool) -> Option<IDWriteTextLayout> {
        unsafe {
            let key = ((size * 4.0) as u32, weight);
            let fmt = match self.formats.borrow().get(&key).cloned() { Some(f) => f, None => {
                let wt = match weight { Weight::Regular => DWRITE_FONT_WEIGHT_NORMAL, Weight::Medium => DWRITE_FONT_WEIGHT_MEDIUM, Weight::Bold => DWRITE_FONT_WEIGHT_SEMI_BOLD };
                self.dw.CreateTextFormat(w!("Inter"), &self.fonts, wt, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us")).ok()?
            }};
            self.formats.borrow_mut().entry(key).or_insert_with(|| fmt.clone());
            let t: Vec<u16> = s.encode_utf16().collect();
            let l = self.dw.CreateTextLayout(&t, &fmt, w.max(1.0), 2000.0).ok()?;
            let _ = l.SetTextAlignment(match align { Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING, Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER, Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING });
            let lh = (size * if wrap { 1.42 } else { 1.3 }).round();
            let _ = l.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, lh, (lh - size) / 2.0 + size * 0.86);
            let all = DWRITE_TEXT_RANGE { startPosition: 0, length: t.len() as u32 };
            if let Ok(l1) = l.cast::<IDWriteTextLayout1>() { let _ = l1.SetCharacterSpacing(0.0, if size > 18.0 { -0.022 * size } else { -0.008 * size }, 0.0, all); }
            if !wrap {
                let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                if let Ok(e) = self.dw.CreateEllipsisTrimmingSign(&fmt) { let _ = l.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &e); }
            }
            Some(l)
        }
    }
    pub fn text(&self, s: &str, x: f32, y: f32, w: f32, size: f32, weight: Weight, align: Align, c: Col) {
        if let Some(l) = self.layout(s, w, size, weight, align, false) { unsafe { self.rt().DrawTextLayout(Vector2 { x, y }, &l, &self.ink(c), D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT) } }
    }
    pub fn para(&self, s: &str, x: f32, y: f32, w: f32, size: f32, c: Col) -> f32 {
        let Some(l) = self.layout(s, w, size, Weight::Regular, Align::Left, true) else { return 0.0 };
        unsafe { self.rt().DrawTextLayout(Vector2 { x, y }, &l, &self.ink(c), D2D1_DRAW_TEXT_OPTIONS_NONE) }
        self.size_of(&l).1
    }
    fn size_of(&self, l: &IDWriteTextLayout) -> (f32, f32) { let mut m = DWRITE_TEXT_METRICS::default(); unsafe { let _ = l.GetMetrics(&mut m); } (m.widthIncludingTrailingWhitespace, m.height) }
    pub fn para_height(&self, s: &str, w: f32, size: f32) -> f32 { self.layout(s, w, size, Weight::Regular, Align::Left, true).map_or(0.0, |l| self.size_of(&l).1) }
    pub fn width(&self, s: &str, size: f32, weight: Weight) -> f32 { self.layout(s, 2000.0, size, weight, Align::Left, false).map_or(0.0, |l| self.size_of(&l).0) }

    fn bitmap(&self, key: (u8, usize), make: impl FnOnce() -> Option<(Vec<u8>, u32, u32)>) -> Option<ID2D1Bitmap> {
        if let Some(b) = self.bitmaps.borrow().get(&key) { return Some(b.clone()); }
        let (px, w, h) = make()?;
        let p = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0 };
        let b = unsafe { self.rt().CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(px.as_ptr() as _), w * 4, &p).ok()? };
        self.bitmaps.borrow_mut().insert(key, b.clone());
        Some(b)
    }
    /// One picture from an artwork set. `keep` puts it in the small cache that survives `trim`.
    pub fn art(&self, a: Art, i: usize, at: R, opacity: f32, keep: bool) {
        let set = frames(a); let i = i.min(set.len().saturating_sub(1));
        let Some(raw) = set.get(i) else { return };
        let b = self.bitmap((a as u8 + if keep { 100 } else { 0 }, i), || {
            let mut d = image_webp::WebPDecoder::new(std::io::Cursor::new(*raw)).ok()?;
            let (w, h) = d.dimensions(); let mut buf = vec![0u8; d.output_buffer_size()?]; d.read_image(&mut buf).ok()?;
            let mut o = Vec::with_capacity((w * h * 4) as usize);
            for p in buf.chunks_exact(if d.has_alpha() { 4 } else { 3 }) { let al = *p.get(3).unwrap_or(&255) as u32; let m = |v: u8| ((v as u32 * al + 127) / 255) as u8; o.extend([m(p[2]), m(p[1]), m(p[0]), al as u8]); }
            Some((o, w, h))
        });
        if let Some(b) = b { unsafe { self.rt().DrawBitmap(&b, Some(&at.d2d()), opacity, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None) } }
    }
    /// Soft shadow for a rounded card, worked out once at half size and stretched.
    pub fn shadow(&self, card: R, rad: f32, pad: f32, strength: f32) {
        let (w, h) = (((card.w + 2.0 * pad) / 2.0) as u32, ((card.h + 2.0 * pad) / 2.0) as u32);
        let b = self.bitmap((200, (strength * 100.0) as usize + ((h as usize) << 8)), || {
            let mut o = Vec::with_capacity((w * h * 4) as usize);
            let dist = |x: f32, y: f32, dy: f32, shrink: f32| {
                let (hx, hy) = (card.w / 2.0 - shrink, card.h / 2.0 - shrink);
                let qx = (x - card.w / 2.0 - pad).abs() - hx + rad; let qy = (y - card.h / 2.0 - pad - dy).abs() - hy + rad;
                qx.max(qy).min(0.0) + (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() - rad
            };
            let soft = |d: f32, s: f32| 1.0 / (1.0 + (d / s * 1.7).clamp(-30.0, 30.0).exp());
            for y in 0..h { for x in 0..w {
                let (fx, fy) = (x as f32 * 2.0 + 1.0, y as f32 * 2.0 + 1.0);
                let a = strength * (0.62 * soft(dist(fx, fy, 9.0, 8.0), 12.0) + 0.38 * soft(dist(fx, fy, 2.0, 1.0), 4.0));
                let edge = (fx.min(card.w + 2.0 * pad - fx).min(fy).min(card.h + 2.0 * pad - fy) / 10.0).min(1.0);
                o.extend([0, 0, 0, (a * edge * 255.0) as u8]);
            } }
            Some((o, w, h))
        });
        if let Some(b) = b { unsafe { self.rt().DrawBitmap(&b, Some(&r(card.x - pad, card.y - pad, card.w + 2.0 * pad, card.h + 2.0 * pad).d2d()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None) } }
    }
}
