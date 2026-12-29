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
        Foundation::{COLORREF, SIZE},
        Graphics::Gdi::{
            ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
            CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, FF_DONTCARE, GGO_GRAY8_BITMAP, GGO_METRICS,
            GGI_MARK_NONEXISTING_GLYPHS, GLYPHMETRICS, GdiFlush, GetGlyphIndicesW,
            GetGlyphOutlineW, GetTextExtentPoint32W, GetTextMetricsW, HDC, HFONT, LOGFONTW, MAT2,
            OUT_TT_PRECIS, SelectObject, SetBkMode, SetTextColor, TEXTMETRICW, TRANSPARENT,
            TextOutW,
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
    emoji_fonts: HashMap<u16, HFONT>,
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
            emoji_fonts: HashMap::new(),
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

    fn ensure_emoji_font(&mut self, size_px: u16) -> Option<HFONT> {
        let size_px = size_px.max(1);
        if let Some(&hfont) = self.emoji_fonts.get(&size_px) {
            return Some(hfont);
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
        let face: Vec<u16> = "Segoe UI Emoji"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let copy_len = face.len().min(logfont.lfFaceName.len());
        logfont.lfFaceName[..copy_len].copy_from_slice(&face[..copy_len]);
        // SAFETY: `logfont` is initialized and null-terminated.
        let hfont = unsafe {
            CreateFontW(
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
            )
        };
        if hfont.is_invalid() {
            return None;
        }
        self.emoji_fonts.insert(size_px, hfont);
        Some(hfont)
    }

    fn rasterize_emoji(&mut self, character: char, size_px: u16) -> Option<(GdiGlyphMetrics, Vec<u8>)> {
        let size_px = size_px.clamp(8, 128);
        let hfont = self.ensure_emoji_font(size_px)?;
        let mut buf = [0u16; 2];
        let utf16 = character.encode_utf16(&mut buf);

        // SAFETY: create a temporary memory DC for DIB emoji rasterization so `self.hdc` stays clean.
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        if mem_dc.is_invalid() {
            return None;
        }
        // SAFETY: `hfont` is valid and owned by `self`.
        let old_font = unsafe { SelectObject(mem_dc, hfont.into()) };

        let mut extent = SIZE::default();
        let got_extent = unsafe { GetTextExtentPoint32W(mem_dc, utf16, &mut extent) }.as_bool();
        let advance = if got_extent && extent.cx > 0 {
            extent.cx as f32
        } else {
            f32::from(size_px)
        };
        let mut tm = TEXTMETRICW::default();
        let ascent = if unsafe { GetTextMetricsW(mem_dc, &mut tm) }.as_bool() {
            tm.tmAscent
        } else {
            i32::from(size_px) * 4 / 5
        };

        let canvas_w = ((advance.ceil() as i32) + 8).clamp(i32::from(size_px), 256);
        let canvas_h = (i32::from(size_px) * 2).clamp(16, 256);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: canvas_w,
                biHeight: -canvas_h, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: valid `mem_dc` and initialized `BITMAPINFO`.
        let hbitmap = unsafe { CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }
            .ok();
        let Some(hbitmap) = hbitmap else {
            unsafe {
                SelectObject(mem_dc, old_font);
                let _ = DeleteDC(mem_dc);
            }
            return None;
        };
        if hbitmap.is_invalid() || bits.is_null() {
            unsafe {
                if !hbitmap.is_invalid() {
                    let _ = DeleteObject(hbitmap.into());
                }
                SelectObject(mem_dc, old_font);
                let _ = DeleteDC(mem_dc);
            }
            return None;
        }

        let pixel_count = (canvas_w as usize) * (canvas_h as usize);
        // SAFETY: `bits` points to `pixel_count * 4` writable bytes allocated by `CreateDIBSection`.
        unsafe {
            std::ptr::write_bytes(bits.cast::<u8>(), 0, pixel_count * 4);
        }
        let old_bitmap = unsafe { SelectObject(mem_dc, hbitmap.into()) };
        unsafe {
            SetBkMode(mem_dc, TRANSPARENT);
            SetTextColor(mem_dc, COLORREF(0x00FF_FFFF));
            let _ = TextOutW(mem_dc, 2, 2, utf16);
            let _ = GdiFlush();
        }

        // SAFETY: GDI has flushed drawing to the DIB memory.
        let slice = unsafe { std::slice::from_raw_parts(bits.cast::<u8>(), pixel_count * 4) };
        let mut min_x = canvas_w;
        let mut min_y = canvas_h;
        let mut max_x = -1_i32;
        let mut max_y = -1_i32;
        for y in 0..canvas_h {
            for x in 0..canvas_w {
                let idx = (y as usize * canvas_w as usize + x as usize) * 4;
                let cov = slice[idx].max(slice[idx + 1]).max(slice[idx + 2]);
                if cov > 0 {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }

        let result = if max_x >= min_x && max_y >= min_y {
            let width = (max_x - min_x + 1) as usize;
            let height = (max_y - min_y + 1) as usize;
            let mut alpha = vec![0u8; width * height];
            for row in 0..height {
                for col in 0..width {
                    let sx = (min_x + col as i32) as usize;
                    let sy = (min_y + row as i32) as usize;
                    let idx = (sy * canvas_w as usize + sx) * 4;
                    alpha[row * width + col] =
                        slice[idx].max(slice[idx + 1]).max(slice[idx + 2]);
                }
            }
            let baseline_y = 2 + ascent;
            let ymin = baseline_y - (max_y + 1);
            let xmin = (min_x - 2).max(0);
            Some((
                GdiGlyphMetrics {
                    xmin,
                    ymin,
                    width,
                    height,
                    advance_width: advance.max(width as f32),
                },
                alpha,
            ))
        } else {
            None
        };

        unsafe {
            SelectObject(mem_dc, old_bitmap);
            let _ = DeleteObject(hbitmap.into());
            SelectObject(mem_dc, old_font);
            let _ = DeleteDC(mem_dc);
        }
        result
    }

    fn has_glyph(&mut self, character: char) -> bool {
        if let Some(&cached) = self.has_glyph.get(&character) {
            return cached;
        }
        let mut buf = [0u16; 2];
        let encoded = character.encode_utf16(&mut buf);
        let exists = if encoded.len() == 1 {
            let _ = self.ensure_font(15);
            let mut index = [0u16; 1];
            // SAFETY: `self.hdc` has a selected font and `buf` holds 1 UTF-16 unit.
            let count = unsafe {
                GetGlyphIndicesW(
                    self.hdc,
                    PCWSTR(buf.as_ptr()),
                    1,
                    index.as_mut_ptr(),
                    GGI_MARK_NONEXISTING_GLYPHS,
                )
            };
            count == 1 && index[0] != 0xFFFF
        } else {
            false
        };
        let final_exists = if exists {
            true
        } else if is_emoji_codepoint(character) {
            self.rasterize_emoji(character, 16).is_some()
        } else {
            false
        };
        self.has_glyph.insert(character, final_exists);
        final_exists
    }

    fn rasterize(&mut self, character: char, size: f32) -> (GdiGlyphMetrics, Vec<u8>) {
        let size_px = size.round().clamp(1.0, 256.0) as u16;
        if let Some(entry) = self.glyphs.get(&(character, size_px)) {
            return entry.clone();
        }
        if !self.has_glyph(character) {
            let empty = (GdiGlyphMetrics::default(), Vec::new());
            self.glyphs.insert((character, size_px), empty.clone());
            return empty;
        }
        if character as u32 > u32::from(u16::MAX) || is_emoji_codepoint(character) {
            if let Some(entry) = self.rasterize_emoji(character, size_px) {
                if self.glyphs.len() > 2048 {
                    self.glyphs.clear();
                }
                self.glyphs.insert((character, size_px), entry.clone());
                return entry;
            }
            if character as u32 > u32::from(u16::MAX) {
                let empty = (GdiGlyphMetrics::default(), Vec::new());
                self.glyphs.insert((character, size_px), empty.clone());
                return empty;
            }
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
        for (_, hfont) in self.emoji_fonts.drain() {
            // SAFETY: each emoji HFONT is owned by `self`.
            unsafe {
                let _ = DeleteObject(hfont.into());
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

fn is_emoji_codepoint(ch: char) -> bool {
    let code = ch as u32;
    matches!(
        code,
        0x231A..=0x23FA | 0x2600..=0x27BF | 0x2B50 | 0x2B55 | 0x1F300..=0x1FAFF
    )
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

/// Rasterizes an emoji string in full native Windows color (`COLR`/`CPAL` Fluent Emoji)
/// using Direct2D + DirectWrite (`D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT`) onto a
/// software WIC bitmap.
///
/// Returns tightly cropped premultiplied RGBA8 `(width, height, pixels)`.
pub fn rasterize_color_emoji(emoji: &str, size_px: f32) -> Option<(u32, u32, Vec<u8>)> {
    use std::sync::OnceLock;
    type EmojiCache = Mutex<HashMap<(String, u16), Option<(u32, u32, Vec<u8>)>>>;
    static CACHE: OnceLock<EmojiCache> = OnceLock::new();

    if emoji.is_empty() || !size_px.is_finite() || size_px <= 0.0 {
        return None;
    }
    // Quantize to 2px buckets (`8..=128`) so rising emoji animations hit cache cleanly.
    let key_size = ((size_px * 0.5).round().clamp(4.0, 64.0) as u16) * 2;
    let key = (emoji.to_owned(), key_size);
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(cached) = guard.get(&key)
    {
        return cached.clone();
    }

    let rendered = render_color_emoji_d2d(emoji, f32::from(key_size));
    if let Ok(mut guard) = cache.lock() {
        if guard.len() > 256 {
            guard.clear();
        }
        guard.insert(key, rendered.clone());
    }
    rendered
}

fn render_color_emoji_d2d(emoji: &str, size_px: f32) -> Option<(u32, u32, Vec<u8>)> {
    use std::cell::RefCell;
    use windows::{
        Win32::{
            Graphics::{
                Direct2D::{
                    Common::{
                        D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
                    },
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_SINGLE_THREADED,
                    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                    D2D1CreateFactory, ID2D1Factory,
                },
                DirectWrite::{
                    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                    DWRITE_TEXT_ALIGNMENT_CENTER, DWriteCreateFactory, IDWriteFactory,
                },
                Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                Imaging::{
                    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
                    WICBitmapCacheOnLoad,
                },
            },
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            },
        },
        core::w,
    };

    struct D2dEmojiResources {
        wic: IWICImagingFactory,
        d2d: ID2D1Factory,
        dwrite: IDWriteFactory,
    }

    thread_local! {
        static D2D_EMOJI_RESOURCES: RefCell<Option<D2dEmojiResources>> = const { RefCell::new(None) };
    }

    let canvas_dim = (size_px * 1.75).ceil().clamp(16.0, 256.0) as u32;
    let stride = canvas_dim.checked_mul(4)?;
    let byte_len = stride.checked_mul(canvas_dim)? as usize;
    let mut bgra = vec![0u8; byte_len];

    // SAFETY: Standard Win32 COM + WIC + Direct2D + DirectWrite software rendering.
    // Factories are cached per-thread so animations avoid repeated COM factory creation.
    let ok = D2D_EMOJI_RESOURCES.with(|slot| {
        let mut guard = slot.borrow_mut();
        if guard.is_none() {
            unsafe {
                // Ignore RPC_E_CHANGED_MODE if the calling thread was already initialized.
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                let wic: IWICImagingFactory =
                    CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
                let d2d: ID2D1Factory =
                    D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
                let dwrite: IDWriteFactory =
                    DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
                *guard = Some(D2dEmojiResources { wic, d2d, dwrite });
            }
        }
        let res = guard.as_ref()?;
        unsafe {
            let bitmap = res
                .wic
                .CreateBitmap(
                    canvas_dim,
                    canvas_dim,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapCacheOnLoad,
                )
                .ok()?;

            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let rt = res.d2d.CreateWicBitmapRenderTarget(&bitmap, &props).ok()?;

            let format = res
                .dwrite
                .CreateTextFormat(
                    w!("Segoe UI Emoji"),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size_px,
                    w!("en-us"),
                )
                .ok()?;
            let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

            let brush = rt
                .CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 1.0,
                    },
                    None,
                )
                .ok()?;

            let utf16: Vec<u16> = emoji.encode_utf16().collect();
            let rect = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: canvas_dim as f32,
                bottom: canvas_dim as f32,
            };

            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            rt.DrawText(
                &utf16,
                &format,
                &rect,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            rt.EndDraw(None, None).ok()?;

            bitmap.CopyPixels(std::ptr::null(), stride, &mut bgra).ok()?;
            Some(true)
        }
    })?;
    if !ok {
        return None;
    }

    let mut min_x = canvas_dim;
    let mut min_y = canvas_dim;
    let mut max_x = 0_u32;
    let mut max_y = 0_u32;
    let mut any_ink = false;
    for y in 0..canvas_dim {
        for x in 0..canvas_dim {
            let i = ((y * canvas_dim + x) * 4) as usize;
            if bgra[i + 3] > 0 {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
                any_ink = true;
            }
        }
    }
    if !any_ink {
        return None;
    }

    let width = max_x - min_x + 1;
    let height = max_y - min_y + 1;
    let mut rgba = vec![0u8; (width * height * 4) as usize];
    for row in 0..height {
        for col in 0..width {
            let si = (((min_y + row) * canvas_dim + (min_x + col)) * 4) as usize;
            let di = ((row * width + col) * 4) as usize;
            // Convert PBGRA -> premultiplied RGBA.
            rgba[di] = bgra[si + 2];
            rgba[di + 1] = bgra[si + 1];
            rgba[di + 2] = bgra[si];
            rgba[di + 3] = bgra[si + 3];
        }
    }
    Some((width, height, rgba))
}

#[cfg(test)]
mod color_emoji_tests {
    use super::*;

    #[test]
    fn rasterize_color_emoji_produces_full_color_pixels() {
        let (w, h, rgba) = rasterize_color_emoji("🐱", 24.0).expect("cat emoji bitmap");
        assert!(w > 8 && h > 8, "unexpected size: {w}x{h}");
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        let has_color = rgba
            .chunks_exact(4)
            .any(|p| p[3] > 200 && (p[0] != p[1] || p[1] != p[2]));
        assert!(has_color, "expected multicolor COLR/CPAL pixels, got monochrome");

        let (hw, hh, hrgba) = rasterize_color_emoji("❤️", 24.0).expect("heart emoji bitmap");
        assert!(hw > 8 && hh > 8);
        let has_red = hrgba
            .chunks_exact(4)
            .any(|p| p[3] > 200 && p[0] > 180 && p[0] > p[1].saturating_add(40));
        assert!(has_red, "expected glossy red heart pixels");
    }

    #[test]
    fn rasterize_color_emoji_rejects_invalid_inputs() {
        assert!(rasterize_color_emoji("", 24.0).is_none());
        assert!(rasterize_color_emoji("🐱", 0.0).is_none());
        assert!(rasterize_color_emoji("🐱", -10.0).is_none());
        assert!(rasterize_color_emoji("🐱", f32::NAN).is_none());
        assert!(rasterize_color_emoji("🐱", f32::INFINITY).is_none());
    }
}
