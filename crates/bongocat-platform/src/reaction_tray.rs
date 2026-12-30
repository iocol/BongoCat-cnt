//! Ultra-lightweight native Win32 layered popup window for the below-cat
//! emoji reaction tray (Option A: compact single-row quick strip + right `▾`
//! expand toggle into a multi-row grid with vertical scrolling and smooth
//! scale/fade/expand animations).
//!
//! Uses `UpdateLayeredWindow` with premultiplied BGRA32 pixels and full-color
//! Fluent Emoji bitmaps from [`crate::gdi_font::rasterize_color_emoji`].
//! Zero WebView2, zero extra GPU swapchain, never steals focus (`MA_NOACTIVATE`).

use std::ffi::c_void;
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Instant;

use windows::Win32::Foundation::{
    COLORREF, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetMonitorInfoW,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetWindowLongPtrW, HWND_TOPMOST, IDC_HAND, LoadCursorW, MA_NOACTIVATE, RegisterClassW,
    SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetCursor, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WM_LBUTTONDOWN, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_NCDESTROY, WM_RBUTTONUP, WM_SETCURSOR, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

const TRAY_CLASS_NAME: PCWSTR = w!("BongoCatCntReactionTrayWindow");
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
const MAX_EXPANDED_ROWS: usize = 4;
const OPEN_ANIM_SECS: f32 = 0.18;
const CLOSE_ANIM_SECS: f32 = 0.16;
const EXPAND_ANIM_SECS: f32 = 0.18;

/// Event emitted by [`ReactionTrayWindow`] when the user interacts with the tray.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReactionTrayEvent {
    Click { index: usize },
    CloseRequested,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrayHit {
    Emoji(usize),
    ToggleExpand,
}

#[derive(Clone, Copy, Debug)]
struct TrayMetrics {
    pad_x: f32,
    pad_y: f32,
    tile_size: f32,
    tile_gap: f32,
    radius: f32,
    toggle_btn_w: f32,
    toggle_col_gap: f32,
}

impl TrayMetrics {
    fn from_scale(scale: f32) -> Self {
        let s = clamped_scale(scale);
        Self {
            pad_x: 6.0 * s,
            pad_y: 5.0 * s,
            tile_size: 26.0 * s,
            tile_gap: 3.0 * s,
            radius: 10.0 * s,
            toggle_btn_w: 24.0 * s,
            toggle_col_gap: 4.0 * s,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct TrayLayout {
    metrics: TrayMetrics,
    grid_cols: usize,
    needs_expand: bool,
    total_rows: usize,
    visible_rows: usize,
    collapsed_h: f32,
    expanded_h: f32,
    grid_right: f32,
    toggle_rect: Option<(f32, f32, f32, f32)>,
    has_vscroll: bool,
    max_scroll_y: f32,
}

fn clamped_scale(scale: f32) -> f32 {
    scale.clamp(0.42, 4.0)
}

fn compute_tray_layout(width: u32, emoji_count: usize, scale: f32) -> TrayLayout {
    let m = TrayMetrics::from_scale(scale);
    let stride = m.tile_size + m.tile_gap;
    let inner_w = (width as f32 - m.pad_x * 2.0).max(m.tile_size);
    let full_cols = ((inner_w + m.tile_gap) / stride).floor().max(1.0) as usize;
    let needs_expand = emoji_count > full_cols;
    let collapsed_h = m.pad_y * 2.0 + m.tile_size;

    if !needs_expand {
        return TrayLayout {
            metrics: m,
            grid_cols: full_cols,
            needs_expand: false,
            total_rows: 1,
            visible_rows: 1,
            collapsed_h,
            expanded_h: collapsed_h,
            grid_right: width as f32 - m.pad_x,
            toggle_rect: None,
            has_vscroll: false,
            max_scroll_y: 0.0,
        };
    }

    let toggle_col_w = m.toggle_btn_w + m.toggle_col_gap;
    let grid_cols = ((inner_w - toggle_col_w + m.tile_gap) / stride)
        .floor()
        .max(1.0) as usize;
    let total_rows = emoji_count.div_ceil(grid_cols).max(1);
    let visible_rows = total_rows.min(MAX_EXPANDED_ROWS);
    let expanded_h =
        m.pad_y * 2.0 + visible_rows as f32 * m.tile_size + visible_rows.saturating_sub(1) as f32 * m.tile_gap;
    let content_h =
        total_rows as f32 * m.tile_size + total_rows.saturating_sub(1) as f32 * m.tile_gap;
    let viewport_h =
        visible_rows as f32 * m.tile_size + visible_rows.saturating_sub(1) as f32 * m.tile_gap;
    let toggle_x = width as f32 - m.pad_x - m.toggle_btn_w;
    let grid_right = toggle_x - m.toggle_col_gap;
    let has_vscroll = total_rows > visible_rows;

    TrayLayout {
        metrics: m,
        grid_cols,
        needs_expand: true,
        total_rows,
        visible_rows,
        collapsed_h,
        expanded_h,
        grid_right,
        toggle_rect: Some((toggle_x, m.pad_y, m.toggle_btn_w, m.tile_size)),
        has_vscroll,
        max_scroll_y: (content_h - viewport_h).max(0.0),
    }
}

fn current_anim_value(from: f32, target: f32, started_at: Option<Instant>, duration_secs: f32, now: Instant) -> (f32, bool) {
    let Some(start) = started_at else {
        return (target, false);
    };
    let elapsed = now.saturating_duration_since(start).as_secs_f32();
    let total = duration_secs.max(0.001);
    if elapsed >= total {
        return (target, false);
    }
    let t = (elapsed / total).clamp(0.0, 1.0);
    let ease = 1.0 - (1.0 - t).powi(3);
    ((from + (target - from) * ease).clamp(0.0, 1.0), true)
}

#[allow(clippy::too_many_arguments)]
fn hit_test_tray(
    client_x: f32,
    client_y: f32,
    width: u32,
    height: u32,
    scale: f32,
    emoji_count: usize,
    expanded: bool,
    scroll_y: f32,
) -> Option<TrayHit> {
    let layout = compute_tray_layout(width, emoji_count, scale);
    let m = layout.metrics;

    if let Some((tx, ty, tw, th)) = layout.toggle_rect
        && client_x >= tx
        && client_x <= tx + tw
        && client_y >= ty
        && client_y <= ty + th
    {
        return Some(TrayHit::ToggleExpand);
    }

    if emoji_count == 0 {
        return None;
    }
    if client_x < m.pad_x || client_x >= layout.grid_right {
        return None;
    }
    let clip_top = m.pad_y;
    let clip_bottom = (height as f32 - m.pad_y).max(clip_top);
    if client_y < clip_top || client_y >= clip_bottom {
        return None;
    }

    let stride = m.tile_size + m.tile_gap;
    let local_x = client_x - m.pad_x;
    let col = (local_x / stride).floor() as usize;
    if col >= layout.grid_cols {
        return None;
    }
    if local_x - col as f32 * stride > m.tile_size {
        return None;
    }

    let eff_scroll = if expanded && layout.has_vscroll {
        scroll_y
    } else {
        0.0
    };
    let local_y = client_y - m.pad_y - eff_scroll;
    if local_y < 0.0 {
        return None;
    }
    let row = (local_y / stride).floor() as usize;
    if !expanded && row > 0 {
        return None;
    }
    if local_y - row as f32 * stride > m.tile_size {
        return None;
    }

    let idx = row * layout.grid_cols + col;
    (idx < emoji_count).then_some(TrayHit::Emoji(idx))
}

fn clamp_to_monitor_work_area(anchor_x: i32, anchor_y: i32, width: u32, height: u32) -> (i32, i32) {
    // SAFETY: `MonitorFromPoint` and `GetMonitorInfoW` take valid initialized structs.
    unsafe {
        let probe = POINT {
            x: anchor_x + (width as i32) / 2,
            y: anchor_y,
        };
        let monitor = MonitorFromPoint(probe, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return (anchor_x, anchor_y);
        }
        let work = info.rcWork;
        let max_x = work.right - width as i32;
        let max_y = work.bottom - height as i32;
        let x = anchor_x.clamp(work.left, max_x.max(work.left));
        let y = anchor_y.clamp(work.top, max_y.max(work.top));
        (x, y)
    }
}

struct TrayState {
    hwnd: HWND,
    anchor_x: i32,
    anchor_y: i32,
    width: u32,
    height: u32,
    scale: f32,
    emojis: Vec<String>,
    target_key: String,
    expanded: bool,
    scroll_y: f32,
    hover: Option<TrayHit>,
    tracking_leave: bool,
    visible: bool,
    want_open: bool,
    open_from: f32,
    open_started_at: Option<Instant>,
    expand_from: f32,
    expand_started_at: Option<Instant>,
    events: Vec<ReactionTrayEvent>,
}

impl TrayState {
    fn layout(&self) -> TrayLayout {
        compute_tray_layout(self.width, self.emojis.len(), self.scale)
    }

    fn clamp_scroll(&mut self) {
        let layout = self.layout();
        if !self.expanded || !layout.has_vscroll {
            self.scroll_y = 0.0;
        } else {
            self.scroll_y = self.scroll_y.clamp(-layout.max_scroll_y, 0.0);
        }
    }

    fn current_open(&self, now: Instant) -> (f32, bool) {
        let target = if self.want_open { 1.0 } else { 0.0 };
        let dur = if self.want_open {
            OPEN_ANIM_SECS
        } else {
            CLOSE_ANIM_SECS
        };
        current_anim_value(self.open_from, target, self.open_started_at, dur, now)
    }

    fn current_expand(&self, now: Instant) -> (f32, bool) {
        let layout = self.layout();
        let target = if self.expanded && layout.needs_expand {
            1.0
        } else {
            0.0
        };
        current_anim_value(
            self.expand_from,
            target,
            self.expand_started_at,
            EXPAND_ANIM_SECS,
            now,
        )
    }

    fn set_want_open(&mut self, open: bool, now: Instant) {
        if self.want_open == open {
            return;
        }
        self.open_from = self.current_open(now).0;
        self.want_open = open;
        self.open_started_at = Some(now);
    }

    fn set_expanded(&mut self, expanded: bool, now: Instant) {
        let layout = self.layout();
        let next = expanded && layout.needs_expand;
        if self.expanded == next {
            return;
        }
        self.expand_from = self.current_expand(now).0;
        self.expanded = next;
        self.expand_started_at = Some(now);
        if !next {
            self.scroll_y = 0.0;
        }
        self.hover = None;
        self.clamp_scroll();
    }

    fn repaint_layered(&mut self, now: Instant) {
        if self.hwnd.is_invalid() || self.width == 0 {
            return;
        }
        let (open_p, open_anim) = self.current_open(now);
        if !open_anim {
            self.open_started_at = None;
            self.open_from = if self.want_open { 1.0 } else { 0.0 };
        }
        let (expand_p, expand_anim) = self.current_expand(now);
        if !expand_anim {
            self.expand_started_at = None;
            let layout = self.layout();
            self.expand_from = if self.expanded && layout.needs_expand {
                1.0
            } else {
                0.0
            };
        }

        if !self.want_open && !open_anim {
            self.visible = false;
            self.hover = None;
            self.tracking_leave = false;
            self.expanded = false;
            self.scroll_y = 0.0;
            self.expand_from = 0.0;
            self.expand_started_at = None;
            // SAFETY: `self.hwnd` is live on its owner thread.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            return;
        }

        let layout = self.layout();
        let bar_h = layout.collapsed_h + (layout.expanded_h - layout.collapsed_h) * expand_p;
        let height = bar_h.ceil().max(24.0) as u32;
        self.height = height;

        let mut bgra = render_tray_bgra(
            self.width,
            height,
            self.scale,
            &self.emojis,
            self.expanded && layout.needs_expand,
            expand_p,
            self.scroll_y,
            self.hover,
        );

        let s = clamped_scale(self.scale);
        let open_scale = 0.88 + 0.12 * open_p;
        if open_p < 0.999 {
            bgra = scale_centered_top_bgra(&bgra, self.width, height, open_scale);
        }
        let slide_y = (-6.0 * s * (1.0 - open_p)).round() as i32;
        let (clamped_x, clamped_y) =
            clamp_to_monitor_work_area(self.anchor_x, self.anchor_y, self.width, height);
        let dst_y = clamped_y + slide_y;
        let const_alpha = (open_p * 255.0).round().clamp(0.0, 255.0) as u8;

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
                    biHeight: -(height as i32), // top-down DIB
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
                x: clamped_x,
                y: dst_y,
            };
            let size = SIZE {
                cx: self.width as i32,
                cy: height as i32,
            };
            let src_pt = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: const_alpha,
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

            if !self.visible {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                self.visible = true;
            }
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                clamped_x,
                dst_y,
                self.width as i32,
                height as i32,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}

fn scale_centered_top_bgra(src: &[u8], w: u32, h: u32, scale: f32) -> Vec<u8> {
    let mut dst = vec![0u8; w as usize * h as usize * 4];
    if w == 0 || h == 0 || scale <= 0.01 {
        return dst;
    }
    let scaled_w = (w as f32 * scale).max(1.0);
    let ox = (w as f32 - scaled_w) * 0.5;
    let inv = 1.0 / scale;

    for dy in 0..h {
        let sy = (dy as f32 + 0.5) * inv - 0.5;
        if sy < -0.5 || sy > h as f32 - 0.5 {
            continue;
        }
        let sy_c = sy.clamp(0.0, (h - 1) as f32);
        let y0 = sy_c.floor() as u32;
        let y1 = (y0 + 1).min(h - 1);
        let fy = sy_c - y0 as f32;
        for dx in 0..w {
            let sx = (dx as f32 + 0.5 - ox) * inv - 0.5;
            if sx < -0.5 || sx > w as f32 - 0.5 {
                continue;
            }
            let sx_c = sx.clamp(0.0, (w - 1) as f32);
            let x0 = sx_c.floor() as u32;
            let x1 = (x0 + 1).min(w - 1);
            let fx = sx_c - x0 as f32;
            let i00 = ((y0 * w + x0) * 4) as usize;
            let i10 = ((y0 * w + x1) * 4) as usize;
            let i01 = ((y1 * w + x0) * 4) as usize;
            let i11 = ((y1 * w + x1) * 4) as usize;
            let di = ((dy * w + dx) * 4) as usize;
            for c in 0..4 {
                let top = f32::from(src[i00 + c]) * (1.0 - fx) + f32::from(src[i10 + c]) * fx;
                let bot = f32::from(src[i01 + c]) * (1.0 - fx) + f32::from(src[i11 + c]) * fx;
                dst[di + c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    dst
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
            if state.hover.is_some()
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
            let next_hover = hit_test_tray(
                x,
                y,
                state.width,
                state.height,
                state.scale,
                state.emojis.len(),
                state.expanded,
                state.scroll_y,
            );
            if next_hover != state.hover {
                state.hover = next_hover;
                state.repaint_layered(Instant::now());
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE_MSG => {
            state.tracking_leave = false;
            if state.hover.take().is_some() {
                state.repaint_layered(Instant::now());
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let layout = state.layout();
            if state.expanded && layout.has_vscroll {
                let delta = ((wparam.0 >> 16) as u16 as i16) as f32;
                let stride = layout.metrics.tile_size + layout.metrics.tile_gap;
                let step = (delta / 120.0) * stride;
                let old = state.scroll_y;
                state.scroll_y += step;
                state.clamp_scroll();
                if (state.scroll_y - old).abs() > 0.01 {
                    state.repaint_layered(Instant::now());
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 as u16 as i16) as f32;
            let y = ((lparam.0 >> 16) as u16 as i16) as f32;
            if let Some(hit) = hit_test_tray(
                x,
                y,
                state.width,
                state.height,
                state.scale,
                state.emojis.len(),
                state.expanded,
                state.scroll_y,
            ) {
                match hit {
                    TrayHit::Emoji(index) => {
                        state.events.push(ReactionTrayEvent::Click { index });
                    }
                    TrayHit::ToggleExpand => {
                        let now = Instant::now();
                        let next_expand = !state.expanded;
                        state.set_expanded(next_expand, now);
                        state.repaint_layered(now);
                    }
                }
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
            anchor_x: 0,
            anchor_y: 0,
            width: 0,
            height: 0,
            scale: 1.0,
            emojis: Vec::new(),
            target_key: String::new(),
            expanded: false,
            scroll_y: 0.0,
            hover: None,
            tracking_leave: false,
            visible: false,
            want_open: false,
            open_from: 0.0,
            open_started_at: None,
            expand_from: 0.0,
            expand_started_at: None,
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
                220,
                36,
                None,
                None,
                Some(hinstance.into()),
                Some((&mut *state as *mut TrayState).cast()),
            )
            .map_err(|e| format!("create reaction tray window: {e}"))?
        };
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
        scale: f32,
        emojis: &[String],
        target_key: &str,
    ) {
        let now = Instant::now();
        let width = width.max(96);
        let scale = clamped_scale(scale);
        let pos_changed = self.state.anchor_x != x || self.state.anchor_y != y;
        let target_changed = self.state.target_key != target_key;
        let emojis_changed = self.state.emojis != emojis;
        let size_or_scale_changed =
            self.state.width != width || (self.state.scale - scale).abs() > 0.001;
        let opening = !self.state.want_open;

        if !pos_changed
            && !target_changed
            && !emojis_changed
            && !size_or_scale_changed
            && !opening
        {
            return;
        }

        self.state.anchor_x = x;
        self.state.anchor_y = y;
        self.state.width = width;
        self.state.scale = scale;

        if emojis_changed {
            self.state.emojis = emojis.to_vec();
            self.state.hover = None;
            let layout = self.state.layout();
            if !layout.needs_expand {
                self.state.expanded = false;
                self.state.expand_from = 0.0;
                self.state.expand_started_at = None;
            }
        }
        if target_changed {
            let was_open = self.state.want_open;
            self.state.target_key = target_key.to_owned();
            self.state.expanded = false;
            self.state.expand_from = 0.0;
            self.state.expand_started_at = None;
            self.state.scroll_y = 0.0;
            self.state.hover = None;
            if was_open {
                // Quick pop feedback when switching between different buddies.
                self.state.open_from = 0.68;
                self.state.open_started_at = Some(now);
            }
        }
        if opening {
            self.state.set_want_open(true, now);
        }
        self.state.clamp_scroll();
        self.state.repaint_layered(now);
    }

    /// Starts the smooth close scale/fade-out animation before hiding the HWND.
    pub fn start_hide(&mut self) {
        if !self.state.want_open {
            return;
        }
        let now = Instant::now();
        self.state.set_want_open(false, now);
        self.state.hover = None;
        self.state.tracking_leave = false;
        self.state.repaint_layered(now);
    }

    /// Immediately hides the tray window without waiting for the close animation.
    pub fn hide(&mut self) {
        if !self.state.visible && !self.state.want_open {
            return;
        }
        self.state.visible = false;
        self.state.want_open = false;
        self.state.open_from = 0.0;
        self.state.open_started_at = None;
        self.state.expanded = false;
        self.state.expand_from = 0.0;
        self.state.expand_started_at = None;
        self.state.hover = None;
        self.state.tracking_leave = false;
        self.state.scroll_y = 0.0;
        // SAFETY: `self.state.hwnd` is live on its owner thread.
        unsafe {
            let _ = ShowWindow(self.state.hwnd, SW_HIDE);
        }
    }

    pub fn is_animating(&self) -> bool {
        let now = Instant::now();
        self.state.current_open(now).1 || self.state.current_expand(now).1
    }

    pub fn tick_animation(&mut self) {
        if self.is_animating() {
            self.state.repaint_layered(Instant::now());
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
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_tray_bgra(
    width: u32,
    height: u32,
    scale: f32,
    emojis: &[String],
    expanded: bool,
    expand_progress: f32,
    scroll_y: f32,
    hover: Option<TrayHit>,
) -> Vec<u8> {
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    if width == 0 || height == 0 {
        return pixels;
    }
    let s = clamped_scale(scale);
    let layout = compute_tray_layout(width, emojis.len(), s);
    let m = layout.metrics;
    let bar_h = height as f32;

    // 1. Dark translucent frosted panel.
    fill_rounded_rect_bgra(
        &mut pixels,
        width,
        height,
        0.0,
        0.0,
        width as f32,
        bar_h,
        m.radius,
        [14.0 / 255.0, 16.0 / 255.0, 20.0 / 255.0, 0.78],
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
        [1.0, 1.0, 1.0, 0.18],
    );

    // 2. Full-color Fluent Emoji grid clipped to the tray body.
    let stride = m.tile_size + m.tile_gap;
    let clip_left = m.pad_x.floor().max(0.0) as i64;
    let clip_right = layout.grid_right.ceil().min(width as f32) as i64;
    let clip_top = m.pad_y.floor().max(0.0) as i64;
    let clip_bottom = (bar_h - m.pad_y).ceil().min(bar_h) as i64;
    let eff_scroll = if expanded && layout.has_vscroll {
        scroll_y.clamp(-layout.max_scroll_y, 0.0)
    } else {
        0.0
    };

    for (idx, emoji) in emojis.iter().enumerate() {
        let row = idx / layout.grid_cols;
        let col = idx % layout.grid_cols;
        if row > 0 && expand_progress <= 0.01 {
            continue;
        }
        let tx = m.pad_x + col as f32 * stride;
        let ty = m.pad_y + row as f32 * stride + eff_scroll;
        if ty + m.tile_size < clip_top as f32 || ty > clip_bottom as f32 {
            continue;
        }
        let row_alpha = if row == 0 {
            1.0
        } else {
            expand_progress.clamp(0.0, 1.0)
        };
        let hovered = hover == Some(TrayHit::Emoji(idx));
        let tile_bg = if hovered {
            [1.0, 0.94, 0.78, 0.30 * row_alpha]
        } else {
            [1.0, 1.0, 1.0, 0.06 * row_alpha]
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
            clip_top,
            clip_bottom,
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
                [1.0, 0.84, 0.36, 0.95 * row_alpha],
                clip_left,
                clip_right,
                clip_top,
                clip_bottom,
            );
        }
        let draw_px = if hovered { 21.5 * s } else { 17.5 * s };
        let pop_y = if hovered { -s } else { 0.0 };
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
                row_alpha,
                clip_left,
                clip_right,
                clip_top,
                clip_bottom,
            );
        }
    }

    // 3. Right-side divider, expand/collapse chevron button (`▾` / `▴`), and optional vertical scrollbar.
    if let Some((tx, ty, tw, th)) = layout.toggle_rect {
        let div_x = (tx - m.toggle_col_gap * 0.5).round() as i64;
        let div_y0 = (m.pad_y + 2.0 * s).round() as i64;
        let div_y1 = (bar_h - m.pad_y - 2.0 * s).round() as i64;
        for py in div_y0..div_y1 {
            blend_bgra(&mut pixels, width, height, div_x, py, [1.0, 1.0, 1.0, 0.16]);
        }

        let hovered = hover == Some(TrayHit::ToggleExpand);
        let btn_bg = if hovered {
            [1.0, 0.88, 0.52, 0.28]
        } else if expanded {
            [1.0, 1.0, 1.0, 0.14]
        } else {
            [1.0, 1.0, 1.0, 0.08]
        };
        fill_rounded_rect_bgra(&mut pixels, width, height, tx, ty, tw, th, 6.0 * s, btn_bg);
        stroke_rounded_rect_bgra(
            &mut pixels,
            width,
            height,
            tx,
            ty,
            tw,
            th,
            6.0 * s,
            (1.0 * s).max(1.0),
            if hovered {
                [1.0, 0.84, 0.36, 0.90]
            } else {
                [1.0, 1.0, 1.0, 0.22]
            },
        );
        draw_chevron_bgra(
            &mut pixels,
            width,
            height,
            tx + tw * 0.5,
            ty + th * 0.5,
            4.6 * s,
            (1.7 * s).max(1.3),
            expanded,
            if hovered {
                [1.0, 0.94, 0.72, 1.0]
            } else {
                [1.0, 1.0, 1.0, 0.92]
            },
        );

        if layout.has_vscroll && expand_progress > 0.15 {
            let track_top = ty + th + 6.0 * s;
            let track_bottom = bar_h - m.pad_y - 2.0 * s;
            let track_h = track_bottom - track_top;
            if track_h >= 12.0 * s {
                let track_w = (3.4 * s).clamp(2.5, 4.5);
                let track_x = tx + (tw - track_w) * 0.5;
                fill_rounded_rect_bgra(
                    &mut pixels,
                    width,
                    height,
                    track_x,
                    track_top,
                    track_w,
                    track_h,
                    track_w * 0.5,
                    [1.0, 1.0, 1.0, 0.16 * expand_progress],
                );
                let thumb_frac = (layout.visible_rows as f32 / layout.total_rows as f32).clamp(0.18, 1.0);
                let thumb_h = (track_h * thumb_frac).max(10.0 * s).min(track_h);
                let prog = if layout.max_scroll_y > 0.01 {
                    (-eff_scroll / layout.max_scroll_y).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let thumb_y = track_top + (track_h - thumb_h) * prog;
                fill_rounded_rect_bgra(
                    &mut pixels,
                    width,
                    height,
                    track_x,
                    thumb_y,
                    track_w,
                    thumb_h,
                    track_w * 0.5,
                    [1.0, 1.0, 1.0, 0.72 * expand_progress],
                );
            }
        }
    }

    pixels
}

fn dist_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let abx = bx - ax;
    let aby = by - ay;
    let len_sq = abx * abx + aby * aby;
    if len_sq <= 1e-6 {
        return ((px - ax).powi(2) + (py - ay).powi(2)).sqrt();
    }
    let t = (((px - ax) * abx + (py - ay) * aby) / len_sq).clamp(0.0, 1.0);
    let cx = ax + abx * t;
    let cy = ay + aby * t;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

#[allow(clippy::too_many_arguments)]
fn draw_chevron_bgra(
    pixels: &mut [u8],
    cw: u32,
    ch: u32,
    cx: f32,
    cy: f32,
    half_w: f32,
    stroke_w: f32,
    pointing_up: bool,
    color: [f32; 4],
) {
    let half_h = half_w * 0.56;
    let (y_edge, y_tip) = if pointing_up {
        (cy + half_h, cy - half_h)
    } else {
        (cy - half_h, cy + half_h)
    };
    let lx = cx - half_w;
    let rx = cx + half_w;
    let half_stroke = stroke_w * 0.5;
    let x0 = ((lx - stroke_w - 1.0).floor() as i64).max(0);
    let y0 = ((cy - half_h - stroke_w - 1.0).floor() as i64).max(0);
    let x1 = ((rx + stroke_w + 1.0).ceil() as i64).min(i64::from(cw));
    let y1 = ((cy + half_h + stroke_w + 1.0).ceil() as i64).min(i64::from(ch));

    for py in y0..y1 {
        for px in x0..x1 {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;
            let d1 = dist_to_segment(fx, fy, lx, y_edge, cx, y_tip);
            let d2 = dist_to_segment(fx, fy, cx, y_tip, rx, y_edge);
            let d = d1.min(d2);
            let cov = (half_stroke + 0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                let mut painted = color;
                painted[3] *= cov;
                blend_bgra(pixels, cw, ch, px, py, painted);
            }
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
    fill_rounded_rect_clipped_bgra(
        pixels,
        cw,
        ch,
        x,
        y,
        w,
        h,
        r,
        color,
        0,
        i64::from(cw),
        0,
        i64::from(ch),
    );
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
    clip_top: i64,
    clip_bottom: i64,
) {
    let x0 = (x.floor() as i64).max(clip_left).max(0);
    let y0 = (y.floor() as i64).max(clip_top).max(0);
    let x1 = ((x + w).ceil() as i64).min(clip_right).min(i64::from(cw));
    let y1 = ((y + h).ceil() as i64).min(clip_bottom).min(i64::from(ch));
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
    clip_top: i64,
    clip_bottom: i64,
) {
    let x0 = (x.floor() as i64).max(0).max(clip_left);
    let y0 = (y.floor() as i64).max(0).max(clip_top);
    let x1 = ((x + w).ceil() as i64).min(i64::from(cw)).min(clip_right);
    let y1 = ((y + h).ceil() as i64).min(i64::from(ch)).min(clip_bottom);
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
    stroke_rounded_rect_clipped_bgra(
        pixels,
        cw,
        ch,
        x,
        y,
        w,
        h,
        r,
        stroke_w,
        color,
        0,
        i64::from(cw),
        0,
        i64::from(ch),
    );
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
    alpha_mul: f32,
    clip_left: i64,
    clip_right: i64,
    clip_top: i64,
    clip_bottom: i64,
) {
    if alpha_mul <= 0.01 || src_rgba.len() < (sw as usize).saturating_mul(sh as usize).saturating_mul(4) {
        return;
    }
    for row in 0..sh {
        let ty = oy + i64::from(row);
        if ty < clip_top || ty >= clip_bottom || ty >= i64::from(ch) {
            continue;
        }
        for col in 0..sw {
            let tx = ox + i64::from(col);
            if tx < clip_left || tx >= clip_right || tx >= i64::from(cw) {
                continue;
            }
            let si = (row as usize * sw as usize + col as usize) * 4;
            let sa = (f32::from(src_rgba[si + 3]) / 255.0) * alpha_mul;
            if sa <= 0.0 {
                continue;
            }
            let di = (ty as usize * cw as usize + tx as usize) * 4;
            let inv = 1.0 - sa;
            let b = f32::from(src_rgba[si + 2]) * alpha_mul + f32::from(dst[di]) * inv;
            let g = f32::from(src_rgba[si + 1]) * alpha_mul + f32::from(dst[di + 1]) * inv;
            let r = f32::from(src_rgba[si]) * alpha_mul + f32::from(dst[di + 2]) * inv;
            let a = f32::from(src_rgba[si + 3]) * alpha_mul + f32::from(dst[di + 3]) * inv;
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
    fn single_row_without_overflow_omits_expand_button() {
        let layout = compute_tray_layout(220, 5, 1.0);
        assert!(!layout.needs_expand);
        assert!(layout.toggle_rect.is_none());
        assert_eq!(layout.visible_rows, 1);
        assert_eq!(
            hit_test_tray(10.0, 12.0, 220, layout.collapsed_h.ceil() as u32, 1.0, 5, false, 0.0),
            Some(TrayHit::Emoji(0))
        );
        assert_eq!(
            hit_test_tray(195.0, 12.0, 220, layout.collapsed_h.ceil() as u32, 1.0, 5, false, 0.0),
            None
        );
    }

    #[test]
    fn overflow_layout_expands_to_multi_row_grid_and_vscrolls() {
        let count = 30;
        let layout = compute_tray_layout(220, count, 1.0);
        assert!(layout.needs_expand);
        assert!(layout.has_vscroll);
        assert_eq!(layout.visible_rows, MAX_EXPANDED_ROWS);
        assert!(layout.expanded_h > layout.collapsed_h);
        assert!(layout.max_scroll_y > 0.0);

        let (tx, ty, tw, th) = layout.toggle_rect.expect("toggle rect expected");
        assert_eq!(
            hit_test_tray(
                tx + tw * 0.5,
                ty + th * 0.5,
                220,
                layout.collapsed_h.ceil() as u32,
                1.0,
                count,
                false,
                0.0
            ),
            Some(TrayHit::ToggleExpand)
        );
        // Collapsed: row 1 is not hit-testable.
        assert_eq!(
            hit_test_tray(10.0, 40.0, 220, layout.collapsed_h.ceil() as u32, 1.0, count, false, 0.0),
            None
        );
        // Expanded: row 1 col 0 hits index `grid_cols`.
        let exp_h = layout.expanded_h.ceil() as u32;
        assert_eq!(
            hit_test_tray(10.0, 40.0, 220, exp_h, 1.0, count, true, 0.0),
            Some(TrayHit::Emoji(layout.grid_cols))
        );
        // Scrolled down by one row (stride = 29px): row 0 position hits index `grid_cols`.
        assert_eq!(
            hit_test_tray(10.0, 12.0, 220, exp_h, 1.0, count, true, -29.0),
            Some(TrayHit::Emoji(layout.grid_cols))
        );
    }

    #[test]
    fn render_tray_bgra_draws_panel_chevron_and_emojis() {
        let emojis: Vec<String> = (0..12).map(|_| "👍".to_owned()).collect();
        let layout = compute_tray_layout(220, emojis.len(), 1.0);
        let h = layout.expanded_h.ceil() as u32;
        let bgra = render_tray_bgra(220, h, 1.0, &emojis, true, 1.0, 0.0, Some(TrayHit::ToggleExpand));
        assert_eq!(bgra.len(), 220 * h as usize * 4);
        assert!(bgra.chunks_exact(4).any(|p| p[3] > 160));
        assert!(
            bgra.chunks_exact(4)
                .any(|p| p[3] > 180 && (p[0] != p[1] || p[1] != p[2])),
            "expected color emoji pixels"
        );
    }
}
