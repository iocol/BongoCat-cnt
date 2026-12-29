//! Native Windows GDI glyph rasterizer + process working-set trimmer.
//!
//! Replaces loading the entire 18.79 MB `C:\Windows\Fonts\msyh.ttc` into `fontdue`
//! (which inflates resident RAM by ~150 MB+ in heap font tables) with on-demand
//! Win32 `GetGlyphOutlineW` rasterization backed by a tiny per-glyph cache.

use std::{
    collections::HashMap,
    ffi::c_void,
    sync::Mutex,
};
use windows::{
    Win32::{
        Graphics::Gdi::{
            ANTIALIASED_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateFontW,
            DEFAULT_CHARSET, DEFAULT_PITCH, DeleteDC, DeleteObject, FF_DONTCARE, GGO_GRAY8_BITMAP,
            GGO_METRICS, GGI_MARK_NONEXISTING_GLYPHS, GLYPHMETRICS, GetGlyphIndicesW,
            GetGlyphOutlineW, GetTextMetricsW, HDC, HFONT, LOGFONTW, MAT2, OUT_TT_PRECIS,
            SelectObject, TEXTMETRICW,
        },
        System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize},
    },
    core::PCWSTR,
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GdiGlyphMetrics {
    pub xmin: i32,
    pub ymin: i32,
    pub width: usize,
    pub height: usize,
    pub advance_width: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GdiLineMetrics {
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
    pub new_line_size: f32,
}

struct CachedFont {
    hfont: HFONT,
    line_metrics: GdiLineMetrics,
}

struct GdiFontState {
    hdc: HDC,
    fonts: HashMap<u16, CachedFont>,
    glyphs: HashMap<(char, u16), (GdiGlyphMetrics, Vec<u8>)>,
    has_glyph: HashMap<char, bool>,
}

// SAFETY: `GdiFontState` owns its own memory DC and HFONT handles and is only
// accessed exclusively while holding the `Mutex`.
unsafe impl Send for GdiFontState {}

impl GdiFontState {
    fn new() -> Option<Self> {
        // SAFETY: `CreateCompatibleDC(None)` creates a standalone memory DC.
        let hdc = unsafe { CreateCompatibleDC(None) };
        if hdc.is_invalid() {
            return None;
        }
        Some(Self {
            hdc,
            fonts: HashMap::new(),
            glyphs: HashMap::new(),
            has_glyph: HashMap::new(),
        })
    }

    fn ensure_font(&mut self, size_px: u16) -> Option<GdiLineMetrics> {
        let size_px = size_px.max(1);
        if let Some(cached) = self.fonts.get(&size_px) {
            // SAFETY: `self.hdc` and `cached.hfont` are valid handles owned by `self`.
            unsafe {
                SelectObject(self.hdc, cached.hfont.into());
            }
            return Some(cached.line_metrics);
        }

        let mut logfont = LOGFONTW {
            lfHeight: -(i32::from(size_px)),
            lfWeight: 400,
            lfCharSet: DEFAULT_CHARSET,
            lfOutPrecision: OUT_TT_PRECIS,
            lfClipPrecision: CLIP_DEFAULT_PRECIS,
            lfQuality: ANTIALIASED_QUALITY,
            lfPitchAndFamily: DEFAULT_PITCH.0 | FF_DONTCARE.0,
            ..Default::default()
        };
        let face: Vec<u16> = "Microsoft YaHei UI"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let copy_len = face.len().min(logfont.lfFaceName.len());
        logfont.lfFaceName[..copy_len].copy_from_slice(&face[..copy_len]);

        // SAFETY: `logfont` is initialized and null-terminated.
        let hfont = unsafe { CreateFontW(
            logfont.lfHeight,
            0,
            0,
            0,
            logfont.lfWeight,
            0,
            0,
            0,
            logfont.lfCharSet,
            logfont.lfOutPrecision,
            logfont.lfClipPrecision,
            logfont.lfQuality,
            u32::from(logfont.lfPitchAndFamily),
            PCWSTR(logfont.lfFaceName.as_ptr()),
        ) };
        if hfont.is_invalid() {
            return None;
        }
        // SAFETY: `self.hdc` and `hfont` are valid.
        unsafe {
            SelectObject(self.hdc, hfont.into());
        }
        let mut tm = TEXTMETRICW::default();
        let ok = unsafe { GetTextMetricsW(self.hdc, &mut tm) }.as_bool();
        let line_metrics = if ok {
            let ascent = tm.tmAscent as f32;
            let descent = -(tm.tmDescent as f32);
            let new_line_size = tm.tmHeight as f32;
            let line_gap = tm.tmExternalLeading as f32;
            GdiLineMetrics {
                ascent,
                descent,
                line_gap,
                new_line_size,
            }
        } else {
            let s = f32::from(size_px);
            GdiLineMetrics {
                ascent: s * 0.8,
                descent: -s * 0.2,
                line_gap: 0.0,
                new_line_size: s,
            }
        };
        self.fonts.insert(size_px, CachedFont { hfont, line_metrics });
        Some(line_metrics)
    }

    fn has_glyph(&mut self, character: char) -> bool {
        if let Some(&cached) = self.has_glyph.get(&character) {
            return cached;
        }
        let mut buf = [0u16; 2];
        let encoded = character.encode_utf16(&mut buf);
        if encoded.len() != 1 {
            // BMP-only for GDI `GetGlyphIndicesW` fast path; emoji fall back cleanly.
            self.has_glyph.insert(character, false);
            return false;
        }
        let _ = self.ensure_font(15);
        let mut index = [0u16; 1];
        // SAFETY: `self.hdc` has a selected font and `buf` holds 1 UTF-16 unit + NUL.
        let count = unsafe {
            GetGlyphIndicesW(
                self.hdc,
                PCWSTR(buf.as_ptr()),
                1,
                index.as_mut_ptr(),
                GGI_MARK_NONEXISTING_GLYPHS,
            )
        };
        let exists = count == 1 && index[0] != 0xFFFF;
        self.has_glyph.insert(character, exists);
        exists
    }

    fn rasterize(&mut self, character: char, size: f32) -> (GdiGlyphMetrics, Vec<u8>) {
        let size_px = size.round().clamp(1.0, 256.0) as u16;
        if let Some(entry) = self.glyphs.get(&(character, size_px)) {
            return entry.clone();
        }
        if !self.has_glyph(character) || character as u32 > u32::from(u16::MAX) {
            let empty = (GdiGlyphMetrics::default(), Vec::new());
            self.glyphs.insert((character, size_px), empty.clone());
            return empty;
        }
        let _ = self.ensure_font(size_px);
        let identity = MAT2 {
            eM11: fixed_one(),
            eM12: fixed_zero(),
            eM21: fixed_zero(),
            eM22: fixed_one(),
        };
        let mut gm = GLYPHMETRICS::default();
        // SAFETY: query required byte count with null buffer.
        let required = unsafe {
            GetGlyphOutlineW(
                self.hdc,
                character as u32,
                GGO_GRAY8_BITMAP,
                &mut gm,
                0,
                None,
                &identity,
            )
        };
        if required == u32::MAX || required == 0 {
            // Whitespace or non-outline glyph: still grab advance width via GGO_METRICS.
            let mut m = GLYPHMETRICS::default();
            let _ = unsafe {
                GetGlyphOutlineW(
                    self.hdc,
                    character as u32,
                    GGO_METRICS,
                    &mut m,
                    0,
                    None,
                    &identity,
                )
            };
            let metrics = GdiGlyphMetrics {
                xmin: 0,
                ymin: 0,
                width: 0,
                height: 0,
                advance_width: f32::from(m.gmCellIncX),
            };
            let entry = (metrics, Vec::new());
            self.glyphs.insert((character, size_px), entry.clone());
            return entry;
        }

        let mut raw = vec![0u8; required as usize];
        // SAFETY: `raw` has exact size returned by GDI.
        let written = unsafe {
            GetGlyphOutlineW(
                self.hdc,
                character as u32,
                GGO_GRAY8_BITMAP,
                &mut gm,
                required,
                Some(raw.as_mut_ptr().cast::<c_void>()),
                &identity,
            )
        };
        if written == u32::MAX {
            let empty = (GdiGlyphMetrics::default(), Vec::new());
            self.glyphs.insert((character, size_px), empty.clone());
            return empty;
        }

        let width = gm.gmBlackBoxX as usize;
        let height = gm.gmBlackBoxY as usize;
        let stride = (width + 3) & !3;
        let mut alpha = vec![0u8; width * height];
        for row in 0..height {
            let src_start = row * stride;
            let dst_start = row * width;
            for col in 0..width {
                if let Some(&v) = raw.get(src_start + col) {
                    // GGO_GRAY8_BITMAP returns coverage in 0..=64.
                    alpha[dst_start + col] = ((u32::from(v) * 255 + 32) / 64).min(255) as u8;
                }
            }
        }
        let metrics = GdiGlyphMetrics {
            xmin: gm.gmptGlyphOrigin.x,
            ymin: gm.gmptGlyphOrigin.y - gm.gmBlackBoxY as i32,
            width,
            height,
            advance_width: f32::from(gm.gmCellIncX),
        };
        let entry = (metrics, alpha);
        if self.glyphs.len() > 2048 {
            self.glyphs.clear();
        }
        self.glyphs.insert((character, size_px), entry.clone());
        entry
    }
}

impl Drop for GdiFontState {
    fn drop(&mut self) {
        for (_, cached) in self.fonts.drain() {
            // SAFETY: each HFONT is owned by `self`.
            unsafe {
                let _ = DeleteObject(cached.hfont.into());
            }
        }
        if !self.hdc.is_invalid() {
            // SAFETY: memory DC is owned by `self`.
            unsafe {
                let _ = DeleteDC(self.hdc);
            }
        }
    }
}

const fn fixed_one() -> windows::Win32::Graphics::Gdi::FIXED {
    windows::Win32::Graphics::Gdi::FIXED { fract: 0, value: 1 }
}

const fn fixed_zero() -> windows::Win32::Graphics::Gdi::FIXED {
    windows::Win32::Graphics::Gdi::FIXED { fract: 0, value: 0 }
}

pub struct GdiFont {
    state: Mutex<GdiFontState>,
}

impl GdiFont {
    pub fn new_system_ui() -> Option<Self> {
        Some(Self {
            state: Mutex::new(GdiFontState::new()?),
        })
    }

    pub fn has_glyph(&self, character: char) -> bool {
        self.state
            .lock()
            .map(|mut state| state.has_glyph(character))
            .unwrap_or(false)
    }

    pub fn line_metrics(&self, size: f32) -> GdiLineMetrics {
        let size_px = size.round().clamp(1.0, 256.0) as u16;
        self.state
            .lock()
            .ok()
            .and_then(|mut state| state.ensure_font(size_px))
            .unwrap_or_else(|| {
                let s = size.max(1.0);
                GdiLineMetrics {
                    ascent: s * 0.8,
                    descent: -s * 0.2,
                    line_gap: 0.0,
                    new_line_size: s,
                }
            })
    }

    pub fn rasterize(&self, character: char, size: f32) -> (GdiGlyphMetrics, Vec<u8>) {
        self.state
            .lock()
            .map(|mut state| state.rasterize(character, size))
            .unwrap_or_default()
    }

    pub fn measure_text(&self, text: &str, size: f32) -> f32 {
        let Ok(mut state) = self.state.lock() else {
            return 0.0;
        };
        let mut total = 0.0_f32;
        for character in text.chars() {
            if !state.has_glyph(character) {
                continue;
            }
            let (metrics, _) = state.rasterize(character, size);
            total += metrics.advance_width;
        }
        total
    }
}

/// Asks Windows to trim unused pages from this process's working set.
///
/// Safe to call after startup, after closing the settings window, and when
/// entering idle mode; it never drops committed data.
pub fn trim_process_working_set() {
    // SAFETY: `GetCurrentProcess()` returns the pseudo-handle for this process;
    // passing `usize::MAX` for both min and max tells Windows to trim working set.
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}
