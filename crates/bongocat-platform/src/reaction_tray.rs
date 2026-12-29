//! Ultra-lightweight native Win32 layered popup window for the below-cat
//! emoji reaction tray (matching `BongoCat-cnt v1.1.5`'s `reaction-tray` layout).
//!
//! Uses `UpdateLayeredWindow` with premultiplied BGRA32 pixels and full-color
//! Fluent Emoji bitmaps from [`crate::gdi_font::rasterize_color_emoji`].
//! Zero WebView2, zero extra GPU swapchain, never steals focus (`MA_NOACTIVATE`).

use std::ffi::c_void;
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::OnceLock;

use windows::Win32::Foundation::{COLORREF, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_EXSTYLE, GWLP_USERDATA,
    GetWindowLongPtrW, HWND_TOPMOST, IDC_HAND, LoadCursorW, MA_NOACTIVATE, RegisterClassW,
    SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetCursor, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WM_LBUTTONDOWN, WM_MOUSEACTIVATE,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_NCDESTROY, WM_RBUTTONUP,
    WM_SETCURSOR, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use windows::core::{PCWSTR, w};

const TRAY_CLASS_NAME: PCWSTR = w!("BongoCatCntReactionTrayWindow");
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

/// Event emitted by [`ReactionTrayWindow`] when the user interacts with the tray.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReactionTrayEvent {
    Click { index: usize },
    CloseRequested,
}

#[derive(Clone, Copy, Debug)]
struct TrayMetrics {
    pad_x: f32,
    pad_y: f32,
    bar_h: f32,
    tile_size: f32,
    tile_gap: f32,
    radius: f32,
}

impl TrayMetrics {
    fn from_scale(scale: f32) -> Self {
        let s = scale.clamp(0.42, 4.0);
        Self {
            pad_x: 6.0 * s,
            pad_y: 4.5 * s,
            bar_h: 35.0 * s,
            tile_size: 26.0 * s,
            tile_gap: 2.0 * s,
            radius: 10.0 * s,
        }
    }
}

fn clamped_scale(scale: f32) -> f32 {
    scale.clamp(0.42, 4.0)
}

fn tray_font() -> Option<&'static crate::gdi_font::GdiFont> {
    static TRAY_FONT: OnceLock<Option<crate::gdi_font::GdiFont>> = OnceLock::new();
    TRAY_FONT
        .get_or_init(crate::gdi_font::GdiFont::new_system_ui)
        .as_ref()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Returns `(track_left_px, Option<chip_width_px>)` reserving space for the left target chip.
fn track_layout(width: u32, scale: f32, target_nickname: &str) -> (f32, Option<f32>) {
    let s = clamped_scale(scale);
    let m = TrayMetrics::from_scale(s);
    if (width as f32) < 210.0 * s {
        return (m.pad_x, None);
    }
    let label = truncate_chars(target_nickname, 5);
    if label.is_empty() {
        return (m.pad_x, None);
    }
    let font_px = 10.0 * s;
    let text_w = tray_font()
        .map(|f| f.measure_text(&label, font_px))
        .unwrap_or_else(|| label.chars().count() as f32 * 8.5 * s);
    let dot_space = 8.0 * s;
    let max_chip_w = (width as f32 * 0.26).max(32.0 * s);
    let chip_w = (dot_space + text_w + 10.0 * s).clamp(32.0 * s, max_chip_w);
    (m.pad_x + chip_w + 6.0 * s, Some(chip_w))
}

fn content_width_px(emoji_count: usize, scale: f32) -> f32 {
    if emoji_count == 0 {
        return 0.0;
    }
    let m = TrayMetrics::from_scale(scale);
    emoji_count as f32 * m.tile_size + emoji_count.saturating_sub(1) as f32 * m.tile_gap
}

fn max_scroll_px(width: u32, emoji_count: usize, scale: f32, target_nickname: &str) -> f32 {
    let m = TrayMetrics::from_scale(scale);
    let (track_left, _) = track_layout(width, scale, target_nickname);
    let viewport_w = (width as f32 - track_left - m.pad_x).max(0.0);
    (content_width_px(emoji_count, scale) - viewport_w).max(0.0)
}

#[allow(clippy::too_many_arguments)]
fn hit_test_emoji(
    client_x: f32,
    client_y: f32,
    width: u32,
    _height: u32,
    scale: f32,
    scroll_x: f32,
    emoji_count: usize,
    target_nickname: &str,
) -> Option<usize> {
    if emoji_count == 0 {
        return None;
    }
    let m = TrayMetrics::from_scale(scale);
    let (track_left, _) = track_layout(width, scale, target_nickname);
    if client_x < track_left || client_x >= width as f32 - m.pad_x {
        return None;
    }
    if client_y < m.pad_y || client_y >= m.pad_y + m.tile_size {
        return None;
    }
    let local_x = client_x - track_left - scroll_x;
    if local_x < 0.0 {
        return None;
    }
    let stride = m.tile_size + m.tile_gap;
    let idx = (local_x / stride).floor() as usize;
    if idx >= emoji_count {
        return None;
    }
    let in_tile = local_x - idx as f32 * stride;
    (in_tile <= m.tile_size).then_some(idx)
}

/// Returns `(thumb_offset_frac, thumb_width_frac)` for the bottom progress track.
fn progress_bar_geometry(
    width: u32,
    emoji_count: usize,
    scale: f32,
    scroll_x: f32,
    target_nickname: &str,
) -> (f32, f32) {
    let m = TrayMetrics::from_scale(scale);
    let (track_left, _) = track_layout(width, scale, target_nickname);
    let viewport_w = (width as f32 - track_left - m.pad_x).max(1.0);
    let total_w = content_width_px(emoji_count, scale).max(viewport_w);
    let max_scroll = (total_w - viewport_w).max(0.0);
    if max_scroll <= 0.5 {
        return (0.0, 1.0);
    }
    let thumb_w = (viewport_w / total_w).clamp(0.15, 1.0);
    let progress = (-scroll_x / max_scroll).clamp(0.0, 1.0);
    let offset = progress * (1.0 - thumb_w);
    (offset, thumb_w)
}

struct TrayState {
    hwnd: HWND,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale: f32,
    emojis: Vec<String>,
    target_nickname: String,
    scroll_x: f32,
    hover_index: Option<usize>,
    tracking_leave: bool,
    visible: bool,
    events: Vec<ReactionTrayEvent>,
}

impl TrayState {
    fn clamp_scroll(&mut self) {
        let max_scroll = max_scroll_px(
            self.width,
            self.emojis.len(),
            self.scale,
            &self.target_nickname,
        );
        self.scroll_x = self.scroll_x.clamp(-max_scroll, 0.0);
    }

    fn repaint_layered(&self) {
        if self.hwnd.is_invalid() || self.width == 0 || self.height == 0 {
            return;
        }
        let bgra = render_tray_bgra(
            self.width,
            self.height,
            self.scale,
            &self.emojis,
            &self.target_nickname,
            self.scroll_x,
            self.hover_index,
        );
        // SAFETY: `self.hwnd` is a valid layered WS_POPUP owned by this thread.
        unsafe {
            let mem_dc = CreateCompatibleDC(None);
            if mem_dc.is_invalid() {
                return;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: self.width as i32,
                    biHeight: -(self.height as i32), // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let Ok(hbitmap) =
                CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(mem_dc);
                return;
            };
            if hbitmap.is_invalid() || bits.is_null() {
                if !hbitmap.is_invalid() {
                    let _ = DeleteObject(hbitmap.into());
                }
                let _ = DeleteDC(mem_dc);
                return;
            }
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits.cast::<u8>(), bgra.len());
            let old_bitmap = SelectObject(mem_dc, hbitmap.into());

            let dst_pt = POINT {
                x: self.x,
                y: self.y,
            };
            let size = SIZE {
                cx: self.width as i32,
                cy: self.height as i32,
            };
            let src_pt = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&dst_pt),
                Some(&size),
                Some(mem_dc),
                Some(&src_pt),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );

            SelectObject(mem_dc, old_bitmap);
            let _ = DeleteObject(hbitmap.into());
            let _ = DeleteDC(mem_dc);
        }
    }
}

fn ensure_tray_class_registered() -> Result<(), String> {
    static REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();
    REGISTERED
        .get_or_init(|| {
            // SAFETY: registers a process-local Win32 window class with a valid static wndproc.
            unsafe {
                let hinstance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(tray_wnd_proc),
                    hInstance: hinstance.into(),
                    lpszClassName: TRAY_CLASS_NAME,
                    ..Default::default()
                };
                let atom = RegisterClassW(&wc);
                if atom == 0 {
                    let err = windows::core::Error::from_thread();
                    if err.code() != ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
                        return Err(format!("register reaction tray class: {err}"));
                    }
                }
                Ok(())
            }
        })
        .clone()
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        // SAFETY: WM_NCCREATE carries `lpCreateParams` pointing to our boxed `TrayState`.
        let create = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize) };
    }
    // SAFETY: userdata is either null or the live boxed `TrayState` owned by `ReactionTrayWindow`.
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayState };
    if message == WM_NCDESTROY {
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    if state_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    // SAFETY: `tray_wnd_proc` runs strictly on the HWND's owner thread.
    let state = unsafe { &mut *state_ptr };

    match message {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => {
            if state.hover_index.is_some()
                && let Ok(cursor) = unsafe { LoadCursorW(None, IDC_HAND) }
            {
                unsafe { SetCursor(Some(cursor)) };
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_MOUSEMOVE => {
            if !state.tracking_leave {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: `tme` is initialized and references this live HWND.
                if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
                    state.tracking_leave = true;
                }
            }
            let x = (lparam.0 as u16 as i16) as f32;
            let y = ((lparam.0 >> 16) as u16 as i16) as f32;
            let next_hover = hit_test_emoji(
                x,
                y,
                state.width,
                state.height,
                state.scale,
                state.scroll_x,
                state.emojis.len(),
                &state.target_nickname,
            );
            if next_hover != state.hover_index {
                state.hover_index = next_hover;
                state.repaint_layered();
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE_MSG => {
            state.tracking_leave = false;
            if state.hover_index.take().is_some() {
                state.repaint_layered();
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let delta = ((wparam.0 >> 16) as u16 as i16) as f32;
            let step = (delta / 120.0) * (34.0 * state.scale);
            let old = state.scroll_x;
            state.scroll_x += if message == WM_MOUSEHWHEEL {
                -step
            } else {
                step
            };
            state.clamp_scroll();
            if (state.scroll_x - old).abs() > 0.01 {
                state.repaint_layered();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 as u16 as i16) as f32;
            let y = ((lparam.0 >> 16) as u16 as i16) as f32;
            if let Some(index) = hit_test_emoji(
                x,
                y,
                state.width,
                state.height,
                state.scale,
                state.scroll_x,
                state.emojis.len(),
                &state.target_nickname,
            ) {
                state.events.push(ReactionTrayEvent::Click { index });
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            state.events.push(ReactionTrayEvent::CloseRequested);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// Native Win32 layered popup window pinned directly beneath the cat overlay.
pub struct ReactionTrayWindow {
    state: Box<TrayState>,
    _not_send: PhantomData<Rc<()>>,
}

impl ReactionTrayWindow {
    pub fn new() -> Result<Self, String> {
        ensure_tray_class_registered()?;
        let mut state = Box::new(TrayState {
            hwnd: HWND::default(),
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            scale: 1.0,
            emojis: Vec::new(),
            target_nickname: String::new(),
            scroll_x: 0.0,
            hover_index: None,
            tracking_leave: false,
            visible: false,
            events: Vec::new(),
        });
        // SAFETY: creates an unshown layered popup owned by the calling thread.
        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                TRAY_CLASS_NAME,
                w!("BongoCatReactionTray"),
                WS_POPUP,
                0,
                0,
                100,
                39,
                None,
                None,
                Some(hinstance.into()),
                Some((&mut *state as *mut TrayState).cast()),
            )
            .map_err(|e| format!("create reaction tray window: {e}"))?
        };
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
        let _ = ex_style;
        state.hwnd = hwnd;
        Ok(Self {
            state,
            _not_send: PhantomData,
        })
    }

    pub fn show_at(
        &mut self,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        scale: f32,
        emojis: &[String],
        target_nickname: &str,
    ) {
        let width = width.max(48);
        let height = height.max(24);
        let scale = scale.clamp(0.5, 4.0);
        let pos_changed = self.state.x != x || self.state.y != y;
        let target_changed = self.state.target_nickname != target_nickname;
        let content_changed = self.state.width != width
            || self.state.height != height
            || (self.state.scale - scale).abs() > 0.001
            || self.state.emojis != emojis
            || target_changed
            || !self.state.visible;

        if !pos_changed && !content_changed {
            return;
        }
        let emojis_replaced = self.state.emojis != emojis;
        self.state.x = x;
        self.state.y = y;
        self.state.width = width;
        self.state.height = height;
        self.state.scale = scale;
        if emojis_replaced {
            self.state.emojis = emojis.to_vec();
            self.state.hover_index = None;
        }
        if target_changed {
            self.state.target_nickname = target_nickname.to_owned();
            self.state.scroll_x = 0.0;
            self.state.hover_index = None;
        }
        self.state.clamp_scroll();

        if content_changed {
            self.state.repaint_layered();
        }
        // SAFETY: `self.state.hwnd` is live on its owner thread.
        unsafe {
            if !self.state.visible {
                let _ = ShowWindow(self.state.hwnd, SW_SHOWNOACTIVATE);
                self.state.visible = true;
            }
            let _ = SetWindowPos(
                self.state.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                width as i32,
                height as i32,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    pub fn hide(&mut self) {
        if !self.state.visible {
            return;
        }
        self.state.visible = false;
        self.state.hover_index = None;
        self.state.tracking_leave = false;
        self.state.scroll_x = 0.0;
        // SAFETY: `self.state.hwnd` is live on its owner thread.
        unsafe {
            let _ = ShowWindow(self.state.hwnd, SW_HIDE);
        }
    }

    pub fn poll_events(&mut self) -> Vec<ReactionTrayEvent> {
        std::mem::take(&mut self.state.events)
    }
}

impl Drop for ReactionTrayWindow {
    fn drop(&mut self) {
        if !self.state.hwnd.is_invalid() {
            // SAFETY: `DestroyWindow` clears `GWLP_USERDATA` in `WM_NCDESTROY`
            // before `self.state` is dropped right after this impl completes.
            unsafe {
                let _ = DestroyWindow(self.state.hwnd);
            }
            self.state.hwnd = HWND::default();
        }
    }
}

/// Renders the entire tray into tightly packed premultiplied BGRA32 bytes.
pub(crate) fn render_tray_bgra(
    width: u32,
    height: u32,
    scale: f32,
    emojis: &[String],
    target_nickname: &str,
    scroll_x: f32,
    hover_index: Option<usize>,
) -> Vec<u8> {
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    if width == 0 || height == 0 {
        return pixels;
    }
    let s = clamped_scale(scale);
    let m = TrayMetrics::from_scale(s);
    let bar_h = m.bar_h.min(height as f32);

    // 1. Dark translucent frosted bar matching `1.1.5` `.tray-wrap`.
    fill_rounded_rect_bgra(
        &mut pixels,
        width,
        height,
        0.0,
        0.0,
        width as f32,
        bar_h,
        m.radius,
        [14.0 / 255.0, 16.0 / 255.0, 20.0 / 255.0, 0.72],
    );
    stroke_rounded_rect_bgra(
        &mut pixels,
        width,
        height,
        0.0,
        0.0,
        width as f32,
        bar_h,
        m.radius,
        (1.0 * s).max(1.0),
        [1.0, 1.0, 1.0, 0.16],
    );

    // 1b. Warm-gold target recipient badge so users always know who receives the emoji.
    let (track_left, chip_w_opt) = track_layout(width, s, target_nickname);
    if let Some(chip_w) = chip_w_opt {
        let chip_h = (22.0 * s).min((bar_h - 6.0 * s).max(14.0));
        let chip_x = m.pad_x;
        let chip_y = (bar_h - chip_h) * 0.5;
        fill_rounded_rect_bgra(
            &mut pixels,
            width,
            height,
            chip_x,
            chip_y,
            chip_w,
            chip_h,
            6.0 * s,
            [1.0, 0.78, 0.25, 0.22],
        );
        stroke_rounded_rect_bgra(
            &mut pixels,
            width,
            height,
            chip_x,
            chip_y,
            chip_w,
            chip_h,
            6.0 * s,
            (1.0 * s).max(1.0),
            [1.0, 0.80, 0.30, 0.62],
        );
        // Active gold dot indicator.
        fill_circle_bgra(
            &mut pixels,
            width,
            height,
            chip_x + 6.5 * s,
            chip_y + chip_h * 0.5,
            2.1 * s,
            [1.0, 0.82, 0.28, 0.98],
        );
        let label = truncate_chars(target_nickname, 5);
        if let Some(font) = tray_font() {
            draw_text_centered_clipped_bgra(
                &mut pixels,
                width,
                height,
                font,
                &label,
                chip_x + 11.5 * s,
                chip_y + chip_h * 0.5,
                10.0 * s,
                [1.0, 0.95, 0.82, 0.98],
                (chip_x + chip_w - 3.0 * s).ceil() as i64,
            );
        }
        // Subtle vertical divider between target badge and emoji track.
        let div_x = (track_left - 3.0 * s).round() as i64;
        let div_y0 = (7.0 * s).round() as i64;
        let div_y1 = (bar_h - 7.0 * s).round() as i64;
        for py in div_y0..div_y1 {
            blend_bgra(&mut pixels, width, height, div_x, py, [1.0, 1.0, 1.0, 0.16]);
        }
    }

    // 2. Horizontally clipped full-color Fluent Emoji track.
    let clip_left = track_left.floor().max(0.0) as i64;
    let clip_right = (width as f32 - m.pad_x).ceil().min(width as f32) as i64;
    let stride = m.tile_size + m.tile_gap;
    for (idx, emoji) in emojis.iter().enumerate() {
        let tx = track_left + scroll_x + idx as f32 * stride;
        let ty = m.pad_y;
        if tx + m.tile_size < clip_left as f32 || tx > clip_right as f32 {
            continue;
        }
        let hovered = hover_index == Some(idx);
        let tile_bg = if hovered {
            [1.0, 0.94, 0.78, 0.30]
        } else {
            [1.0, 1.0, 1.0, 0.06]
        };
        fill_rounded_rect_clipped_bgra(
            &mut pixels,
            width,
            height,
            tx,
            ty,
            m.tile_size,
            m.tile_size,
            6.0 * s,
            tile_bg,
            clip_left,
            clip_right,
        );
        if hovered {
            stroke_rounded_rect_clipped_bgra(
                &mut pixels,
                width,
                height,
                tx,
                ty,
                m.tile_size,
                m.tile_size,
                6.0 * s,
                (1.35 * s).max(1.0),
                [1.0, 0.84, 0.36, 0.95],
                clip_left,
                clip_right,
            );
        }
        let draw_px = if hovered { 21.5 * s } else { 17.5 * s };
        let pop_y = if hovered { -1.0 * s } else { 0.0 };
        if let Some((ew, eh, ergba)) = crate::gdi_font::rasterize_color_emoji(emoji, draw_px) {
            let ox = (tx + (m.tile_size - ew as f32) * 0.5).round() as i64;
            let oy = (ty + pop_y + (m.tile_size - eh as f32) * 0.5).round() as i64;
            blit_premul_rgba_to_bgra_clipped(
                &mut pixels,
                width,
                height,
                ox,
                oy,
                ew,
                eh,
                &ergba,
                clip_left,
                clip_right,
            );
        }
    }

    // 3. Bottom scroll progress indicator matching `1.1.5` `.tray-progress`.
    let max_scroll = max_scroll_px(width, emojis.len(), s, target_nickname);
    if max_scroll > 0.5 && height as f32 > bar_h + 1.0 {
        let track_x = (10.0 * s).min(width as f32 * 0.20);
        let track_w = (width as f32 - track_x * 2.0).max(8.0);
        let track_h = (2.5 * s).clamp(2.0, 3.5);
        let track_y = (bar_h + 1.5 * s).min((height as f32 - track_h).max(0.0));
        fill_rounded_rect_bgra(
            &mut pixels,
            width,
            height,
            track_x,
            track_y,
            track_w,
            track_h,
            track_h * 0.5,
            [1.0, 1.0, 1.0, 0.22],
        );
        let (off_frac, width_frac) =
            progress_bar_geometry(width, emojis.len(), s, scroll_x, target_nickname);
        fill_rounded_rect_bgra(
            &mut pixels,
            width,
            height,
            track_x + track_w * off_frac,
            track_y,
            (track_w * width_frac).max(4.0),
            track_h,
            track_h * 0.5,
            [1.0, 1.0, 1.0, 0.78],
        );
    }

    pixels
}

fn fill_circle_bgra(
    pixels: &mut [u8],
    cw: u32,
    ch: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    color: [f32; 4],
) {
    let x0 = ((cx - radius - 1.0).floor() as i64).max(0);
    let y0 = ((cy - radius - 1.0).floor() as i64).max(0);
    let x1 = ((cx + radius + 1.0).ceil() as i64).min(i64::from(cw));
    let y1 = ((cy + radius + 1.0).ceil() as i64).min(i64::from(ch));
    for py in y0..y1 {
        for px in x0..x1 {
            let dx = px as f32 + 0.5 - cx;
            let dy = py as f32 + 0.5 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let cov = (radius + 0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                let mut painted = color;
                painted[3] *= cov;
                blend_bgra(pixels, cw, ch, px, py, painted);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_text_centered_clipped_bgra(
    pixels: &mut [u8],
    cw: u32,
    ch: u32,
    font: &crate::gdi_font::GdiFont,
    text: &str,
    x: f32,
    center_y: f32,
    size: f32,
    color: [f32; 4],
    clip_right: i64,
) {
    let ascent = font.line_metrics(size).ascent;
    let baseline = center_y + ascent * 0.36;
    let mut pen = x;
    for character in text.chars() {
        if !font.has_glyph(character) {
            continue;
        }
        let (metrics, bitmap) = font.rasterize(character, size);
        if !bitmap.is_empty() && bitmap.len() >= metrics.width.saturating_mul(metrics.height) {
            for row in 0..metrics.height {
                for col in 0..metrics.width {
                    let cov = f32::from(bitmap[row * metrics.width + col]) / 255.0;
                    if cov <= 0.0 {
                        continue;
                    }
                    let px = (pen + metrics.xmin as f32 + col as f32).round() as i64;
                    if px >= clip_right {
                        continue;
                    }
                    let py = (baseline - metrics.ymin as f32 - metrics.height as f32 + row as f32)
                        .round() as i64;
                    let mut painted = color;
                    painted[3] *= cov;
                    blend_bgra(pixels, cw, ch, px, py, painted);
                }
            }
        }
        pen += metrics.advance_width;
        if pen >= clip_right as f32 {
            break;
        }
    }
}

fn blend_bgra(pixels: &mut [u8], w: u32, h: u32, x: i64, y: i64, rgba: [f32; 4]) {
    if x < 0 || y < 0 || x >= i64::from(w) || y >= i64::from(h) {
        return;
    }
    let alpha = rgba[3].clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    let idx = (y as usize * w as usize + x as usize) * 4;
    let inv = 1.0 - alpha;
    // BGRA byte order.
    let src_b = rgba[2].clamp(0.0, 1.0) * alpha;
    let src_g = rgba[1].clamp(0.0, 1.0) * alpha;
    let src_r = rgba[0].clamp(0.0, 1.0) * alpha;
    let dst_b = f32::from(pixels[idx]) / 255.0;
    let dst_g = f32::from(pixels[idx + 1]) / 255.0;
    let dst_r = f32::from(pixels[idx + 2]) / 255.0;
    let dst_a = f32::from(pixels[idx + 3]) / 255.0;
    pixels[idx] = ((src_b + dst_b * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
    pixels[idx + 1] = ((src_g + dst_g * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
    pixels[idx + 2] = ((src_r + dst_r * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
    pixels[idx + 3] = ((alpha + dst_a * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
}

fn rounded_cov(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    if px < x || py < y || px >= x + w || py >= y + h {
        return 0.0;
    }
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    if r <= 0.0 {
        return 1.0;
    }
    let corners = [
        (x + r, y + r, -1.0, -1.0),
        (x + w - r, y + r, 1.0, -1.0),
        (x + r, y + h - r, -1.0, 1.0),
        (x + w - r, y + h - r, 1.0, 1.0),
    ];
    for (cx, cy, sx, sy) in corners {
        let in_x = if sx < 0.0 { px < cx } else { px > cx };
        let in_y = if sy < 0.0 { py < cy } else { py > cy };
        if in_x && in_y {
            let dist = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
            return (r + 0.5 - dist).clamp(0.0, 1.0);
        }
    }
    1.0
}

#[allow(clippy::too_many_arguments)]
fn fill_rounded_rect_bgra(
    pixels: &mut [u8],
    cw: u32,
    ch: u32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: [f32; 4],
) {
    fill_rounded_rect_clipped_bgra(pixels, cw, ch, x, y, w, h, r, color, 0, i64::from(cw));
}

#[allow(clippy::too_many_arguments)]
fn fill_rounded_rect_clipped_bgra(
    pixels: &mut [u8],
    cw: u32,
    ch: u32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: [f32; 4],
    clip_left: i64,
    clip_right: i64,
) {
    let x0 = (x.floor() as i64).max(clip_left).max(0);
    let y0 = (y.floor() as i64).max(0);
    let x1 = ((x + w).ceil() as i64).min(clip_right).min(i64::from(cw));
    let y1 = ((y + h).ceil() as i64).min(i64::from(ch));
    for py in y0..y1 {
        for px in x0..x1 {
            let cov = rounded_cov(px as f32 + 0.5, py as f32 + 0.5, x, y, w, h, r);
            if cov > 0.0 {
                let mut painted = color;
                painted[3] *= cov;
                blend_bgra(pixels, cw, ch, px, py, painted);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn stroke_rounded_rect_clipped_bgra(
    pixels: &mut [u8],
    cw: u32,
    ch: u32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    stroke_w: f32,
    color: [f32; 4],
    clip_left: i64,
    clip_right: i64,
) {
    let x0 = (x.floor() as i64).max(0).max(clip_left);
    let y0 = (y.floor() as i64).max(0);
    let x1 = ((x + w).ceil() as i64).min(i64::from(cw)).min(clip_right);
    let y1 = ((y + h).ceil() as i64).min(i64::from(ch));
    let iw = (w - stroke_w * 2.0).max(0.0);
    let ih = (h - stroke_w * 2.0).max(0.0);
    let ir = (r - stroke_w).max(0.0);
    for py in y0..y1 {
        for px in x0..x1 {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;
            let outer = rounded_cov(fx, fy, x, y, w, h, r);
            let inner = rounded_cov(fx, fy, x + stroke_w, y + stroke_w, iw, ih, ir);
            let cov = (outer - inner).max(0.0);
            if cov > 0.0 {
                let mut painted = color;
                painted[3] *= cov;
                blend_bgra(pixels, cw, ch, px, py, painted);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn stroke_rounded_rect_bgra(
    pixels: &mut [u8],
    cw: u32,
    ch: u32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    stroke_w: f32,
    color: [f32; 4],
) {
    let x0 = (x.floor() as i64).max(0);
    let y0 = (y.floor() as i64).max(0);
    let x1 = ((x + w).ceil() as i64).min(i64::from(cw));
    let y1 = ((y + h).ceil() as i64).min(i64::from(ch));
    let iw = (w - stroke_w * 2.0).max(0.0);
    let ih = (h - stroke_w * 2.0).max(0.0);
    let ir = (r - stroke_w).max(0.0);
    for py in y0..y1 {
        for px in x0..x1 {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;
            let outer = rounded_cov(fx, fy, x, y, w, h, r);
            let inner = rounded_cov(fx, fy, x + stroke_w, y + stroke_w, iw, ih, ir);
            let cov = (outer - inner).max(0.0);
            if cov > 0.0 {
                let mut painted = color;
                painted[3] *= cov;
                blend_bgra(pixels, cw, ch, px, py, painted);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_premul_rgba_to_bgra_clipped(
    dst: &mut [u8],
    cw: u32,
    ch: u32,
    ox: i64,
    oy: i64,
    sw: u32,
    sh: u32,
    src_rgba: &[u8],
    clip_left: i64,
    clip_right: i64,
) {
    if src_rgba.len() < (sw as usize).saturating_mul(sh as usize).saturating_mul(4) {
        return;
    }
    for row in 0..sh {
        let ty = oy + i64::from(row);
        if ty < 0 || ty >= i64::from(ch) {
            continue;
        }
        for col in 0..sw {
            let tx = ox + i64::from(col);
            if tx < clip_left || tx >= clip_right || tx >= i64::from(cw) {
                continue;
            }
            let si = (row as usize * sw as usize + col as usize) * 4;
            let sa = f32::from(src_rgba[si + 3]) / 255.0;
            if sa <= 0.0 {
                continue;
            }
            let di = (ty as usize * cw as usize + tx as usize) * 4;
            let inv = 1.0 - sa;
            // Premultiplied RGBA -> premultiplied BGRA.
            let b = f32::from(src_rgba[si + 2]) + f32::from(dst[di]) * inv;
            let g = f32::from(src_rgba[si + 1]) + f32::from(dst[di + 1]) * inv;
            let r = f32::from(src_rgba[si]) + f32::from(dst[di + 2]) * inv;
            let a = f32::from(src_rgba[si + 3]) + f32::from(dst[di + 3]) * inv;
            dst[di] = b.round().clamp(0.0, 255.0) as u8;
            dst[di + 1] = g.round().clamp(0.0, 255.0) as u8;
            dst[di + 2] = r.round().clamp(0.0, 255.0) as u8;
            dst[di + 3] = a.round().clamp(0.0, 255.0) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_scroll_hit_test_and_progress_geometry_work() {
        let count = 12;
        let max_scroll = max_scroll_px(220, count, 1.0, "");
        assert!(max_scroll > 0.0);
        assert_eq!(hit_test_emoji(10.0, 12.0, 220, 39, 1.0, 0.0, count, ""), Some(0));
        assert_eq!(hit_test_emoji(40.0, 12.0, 220, 39, 1.0, 0.0, count, ""), Some(1));
        assert_eq!(hit_test_emoji(10.0, 37.0, 220, 39, 1.0, 0.0, count, ""), None);
        // After scrolling left by one tile+gap (30px), x=10 hits tile 1.
        assert_eq!(hit_test_emoji(10.0, 12.0, 220, 39, 1.0, -30.0, count, ""), Some(1));

        // With a target nickname badge, clicking the badge returns None.
        let (track_left, chip_w) = track_layout(220, 1.0, "好友A");
        assert!(chip_w.is_some());
        assert_eq!(hit_test_emoji(10.0, 12.0, 220, 39, 1.0, 0.0, count, "好友A"), None);
        assert_eq!(
            hit_test_emoji(track_left + 4.0, 12.0, 220, 39, 1.0, 0.0, count, "好友A"),
            Some(0)
        );

        let (off0, w0) = progress_bar_geometry(220, count, 1.0, 0.0, "");
        let (off_end, w_end) = progress_bar_geometry(220, count, 1.0, -max_scroll, "");
        assert_eq!(off0, 0.0);
        assert!(w0 >= 0.15 && w0 < 1.0);
        assert!((off_end + w_end - 1.0).abs() < 0.01);

        let (off_fit, w_fit) = progress_bar_geometry(400, 4, 1.0, 0.0, "");
        assert_eq!((off_fit, w_fit), (0.0, 1.0));
    }

    #[test]
    fn render_tray_bgra_draws_dark_bar_and_color_emojis() {
        let emojis = vec!["🐱".to_owned(), "❤️".to_owned(), "👍".to_owned()];
        let bgra = render_tray_bgra(240, 39, 1.0, &emojis, "PeerB", 0.0, Some(1));
        assert_eq!(bgra.len(), 240 * 39 * 4);
        let any_opaque = bgra.chunks_exact(4).any(|p| p[3] > 150);
        assert!(any_opaque, "expected dark frosted bar pixels");
        let any_color = bgra
            .chunks_exact(4)
            .any(|p| p[3] > 180 && (p[0] != p[1] || p[1] != p[2]));
        assert!(any_color, "expected full-color Fluent Emoji pixels inside tray");
    }
}
