//! Split Pro Alt+Tab switcher rendered with Windows Composition + DirectWrite
//! (`Gfx`) and live aspect-correct DWM thumbnails (`Thumbnails::place_preview`).
//!
//! Architecture:
//! - A tiny background thread installs `WH_KEYBOARD_LL` and posts `WM_APP`
//!   messages to the dock's UI thread (never paints on the hook thread).
//! - `AltTabView` lives on the dock's UI thread, owns a `WS_EX_NOREDIRECTIONBITMAP`
//!   window + `DesktopWindowTarget`, and renders the Split Pro layout:
//!   clean DirectWrite window list on the left + one huge live DWM preview on the right.

use std::{
    collections::HashMap,
    mem::size_of,
    path::Path,
    sync::atomic::{AtomicBool, AtomicIsize, Ordering},
    thread,
};

use anyhow::Result;
use muelle_shell::{
    icons::IconImage,
    system::primary_monitor,
    tracker::{self, TrackedWindow},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute},
        System::{
            LibraryLoader::GetModuleHandleW,
            WinRT::Composition::ICompositorDesktopInterop,
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, VK_CONTROL, VK_DELETE, VK_DOWN, VK_ESCAPE, VK_LMENU, VK_MENU,
                VK_RETURN, VK_RMENU, VK_SHIFT, VK_TAB, VK_UP,
            },
            WindowsAndMessaging::{
                CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
                GW_HWNDNEXT, GetCursorPos, GetMessageW, GetTopWindow, GetWindow, HHOOK,
                HWND_TOPMOST, IDC_ARROW, KBDLLHOOKSTRUCT, KillTimer, LLKHF_ALTDOWN, LoadCursorW,
                MA_NOACTIVATE, MSG, PostMessageW, RegisterClassW, SWP_NOACTIVATE, SWP_SHOWWINDOW,
                SetTimer, SetWindowPos, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
                WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONUP, WM_MBUTTONUP,
                WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_SYSKEYDOWN, WM_SYSKEYUP,
                WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
                WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            },
        },
    },
    Foundation::TimeSpan,
    UI::{
        Color,
        Composition::{CompositionSurfaceBrush, ContainerVisual, Desktop::DesktopWindowTarget},
    },
    core::{BOOL, Interface, h, w},
};
use windows_numerics::{Vector2, Vector3};

use crate::{
    appearance::{Look, Material},
    gfx::{Gfx, Ink},
    scene::Theme,
    thumbnails::Thumbnails,
};

pub const MSG_STEP: u32 = WM_APP + 50;
pub const MSG_COMMIT: u32 = WM_APP + 51;
pub const MSG_CANCEL: u32 = WM_APP + 52;
pub const MSG_JUMP: u32 = WM_APP + 53;
pub const MSG_CLOSE: u32 = WM_APP + 54;

const PANEL_W: f32 = 940.0;
const PANEL_H: f32 = 480.0;
const LIST_W: f32 = 290.0;
const PAD: f32 = 10.0;
const ROW_H: f32 = 44.0;
const VISIBLE_ROWS: usize = 10;
const PREVIEW_HDR_H: f32 = 42.0;
const REVEAL_TIMER: usize = 1;
const REVEAL_DELAY_MS: u32 = 90;

static TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn start_hook(dock_hwnd: HWND) {
    TARGET_HWND.store(dock_hwnd.0 as isize, Ordering::Release);
    let _ = thread::Builder::new()
        .name("muelle-alttab-hook".into())
        .spawn(run_hook_thread);
}

pub fn set_inactive() {
    ACTIVE.store(false, Ordering::Release);
}

fn run_hook_thread() {
    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), None, 0) };
    let Ok(hook) = hook else {
        return;
    };
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnhookWindowsHookEx(hook);
    }
    ACTIVE.store(false, Ordering::Release);
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let msg = wparam.0 as u32;
        let vk = kb.vkCode as u16;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        let alt_down = (kb.flags.0 & LLKHF_ALTDOWN.0) != 0;
        let ctrl_down = unsafe { GetAsyncKeyState(i32::from(VK_CONTROL.0)) < 0 };
        let shift_down = unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) < 0 };
        let target = HWND(TARGET_HWND.load(Ordering::Acquire) as *mut _);

        if !target.0.is_null() {
            if is_down && vk == VK_TAB.0 && alt_down && !ctrl_down {
                let delta: isize = if shift_down { -1 } else { 1 };
                ACTIVE.store(true, Ordering::Release);
                unsafe {
                    let _ = PostMessageW(Some(target), MSG_STEP, WPARAM(delta as usize), LPARAM(0));
                }
                return LRESULT(1);
            }

            // Alt can be released while the hook is blind to it (UAC prompt,
            // Win+L, Ctrl+Alt+Del). Without this check the switcher would
            // stay "active" and swallow digits, arrows and Enter system-wide.
            if ACTIVE.load(Ordering::Acquire)
                && !alt_down
                && vk != VK_LMENU.0
                && vk != VK_RMENU.0
                && vk != VK_MENU.0
                && unsafe { GetAsyncKeyState(i32::from(VK_MENU.0)) } >= 0
            {
                ACTIVE.store(false, Ordering::Release);
                unsafe {
                    let _ = PostMessageW(Some(target), MSG_CANCEL, WPARAM(0), LPARAM(0));
                }
                return unsafe { CallNextHookEx(Some(HHOOK::default()), code, wparam, lparam) };
            }

            if ACTIVE.load(Ordering::Acquire) {
                if is_up && (vk == VK_LMENU.0 || vk == VK_RMENU.0) {
                    ACTIVE.store(false, Ordering::Release);
                    unsafe {
                        let _ = PostMessageW(Some(target), MSG_COMMIT, WPARAM(0), LPARAM(0));
                    }
                } else if is_down && vk == VK_ESCAPE.0 {
                    ACTIVE.store(false, Ordering::Release);
                    unsafe {
                        let _ = PostMessageW(Some(target), MSG_CANCEL, WPARAM(0), LPARAM(0));
                    }
                    return LRESULT(1);
                } else if is_down && vk == VK_RETURN.0 {
                    ACTIVE.store(false, Ordering::Release);
                    unsafe {
                        let _ = PostMessageW(Some(target), MSG_COMMIT, WPARAM(0), LPARAM(0));
                    }
                    return LRESULT(1);
                } else if is_down && (vk == VK_DOWN.0 || vk == VK_UP.0) {
                    let delta: isize = if vk == VK_UP.0 { -1 } else { 1 };
                    unsafe {
                        let _ =
                            PostMessageW(Some(target), MSG_STEP, WPARAM(delta as usize), LPARAM(0));
                    }
                    return LRESULT(1);
                } else if is_down && vk == VK_DELETE.0 {
                    unsafe {
                        let _ = PostMessageW(Some(target), MSG_CLOSE, WPARAM(0), LPARAM(0));
                    }
                    return LRESULT(1);
                } else if is_down && (0x31..=0x39).contains(&vk) {
                    let idx = (vk - 0x31) as usize;
                    ACTIVE.store(false, Ordering::Release);
                    unsafe {
                        let _ = PostMessageW(Some(target), MSG_JUMP, WPARAM(idx), LPARAM(0));
                    }
                    return LRESULT(1);
                }
            }
        }
    }
    unsafe { CallNextHookEx(Some(HHOOK::default()), code, wparam, lparam) }
}

pub struct AltTabEntry {
    pub hwnd: isize,
    pub app_id: String,
    pub title: String,
    pub app_name: String,
    pub minimized: bool,
}

pub struct AltTabView {
    hwnd: HWND,
    target: Option<DesktopWindowTarget>,
    thumbnails: Thumbnails,
    entries: Vec<AltTabEntry>,
    selected: usize,
    scroll: usize,
    revealed: bool,
    window_rect: RECT,
    scale: f32,
    light: bool,
    list_content: Option<ContainerVisual>,
    highlight: Option<ContainerVisual>,
    preview_header: Option<ContainerVisual>,
    minimized_fallback: Option<ContainerVisual>,
    preview_slot: RECT,
    /// Icons by app id, taken once when the switcher opens.
    icons: HashMap<String, CompositionSurfaceBrush>,
    /// Windows accent color (indigo when unavailable).
    accent: Color,
    /// Right-pane header (title + subtitle) per entry, drawn on first use.
    headers: Vec<Option<ContainerVisual>>,
    highlight_placed: bool,
}

/// Destroys the window if `show` fails before the view takes ownership.
struct WindowGuard(HWND);

impl Drop for WindowGuard {
    fn drop(&mut self) {
        // SAFETY: The window was created on this thread and is not yet owned
        // by an `AltTabView`.
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

impl Drop for AltTabView {
    fn drop(&mut self) {
        self.thumbnails.sync(&[]);
        self.target = None;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), REVEAL_TIMER);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// Real Windows Z-order (topmost = 0) so Alt+Tab follows actual MRU order.
fn z_order_ranks() -> HashMap<isize, usize> {
    let mut ranks = HashMap::new();
    let mut rank = 0usize;
    unsafe {
        let Ok(mut cur) = GetTopWindow(None) else {
            return ranks;
        };
        while !cur.0.is_null() {
            ranks.insert(cur.0 as isize, rank);
            rank += 1;
            match GetWindow(cur, GW_HWNDNEXT) {
                Ok(next) => cur = next,
                Err(_) => break,
            }
        }
    }
    ranks
}

impl AltTabView {
    pub fn show(
        gfx: &Gfx,
        windows: &[TrackedWindow],
        icons: HashMap<String, CompositionSurfaceBrush>,
        initial_delta: isize,
    ) -> Result<Option<Self>> {
        let ranks = z_order_ranks();
        let mut ordered: Vec<&TrackedWindow> = windows.iter().collect();
        ordered.sort_by_key(|w| {
            let z = ranks.get(&w.hwnd).copied().unwrap_or(usize::MAX);
            (w.minimized, z)
        });
        let fg = tracker::foreground_window();
        if let Some(pos) = ordered.iter().position(|w| w.hwnd == fg) {
            let front = ordered.remove(pos);
            ordered.insert(0, front);
        }

        let entries: Vec<AltTabEntry> = ordered
            .into_iter()
            .filter_map(|w| {
                let title = tracker::title(w.hwnd);
                if title.trim().is_empty() {
                    return None;
                }
                Some(AltTabEntry {
                    hwnd: w.hwnd,
                    app_id: w.app_id.clone(),
                    title,
                    app_name: friendly_app_name(&w.app_id),
                    minimized: w.minimized,
                })
            })
            .collect();

        if entries.is_empty() {
            set_inactive();
            return Ok(None);
        }

        let selected = if entries.len() > 1 {
            if initial_delta >= 0 {
                1
            } else {
                entries.len() - 1
            }
        } else {
            0
        };

        let mut cursor = POINT::default();
        let _ = unsafe { GetCursorPos(&mut cursor) };
        let monitor = muelle_shell::system::monitor_at(cursor).or_else(primary_monitor);
        let (screen, scale) = monitor.map_or(
            (
                RECT {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1080,
                },
                1.0,
            ),
            |m| (m.screen, m.scale),
        );
        let light = crate::appearance::light();

        let hwnd = unsafe {
            let instance = GetModuleHandleW(None)?;
            let class = w!("MuelleAltTabSplitPro");
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(alt_tab_wnd_proc),
                hInstance: instance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: class,
                ..Default::default()
            });
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class,
                w!("Muelle Alt+Tab"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance.into()),
                None,
            )?
        };

        let guard = WindowGuard(hwnd);
        let enable = BOOL::from(true);
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                (&raw const enable).cast(),
                size_of::<BOOL>() as u32,
            );
        }

        let target = unsafe {
            gfx.compositor
                .cast::<ICompositorDesktopInterop>()?
                .CreateDesktopWindowTarget(hwnd, true)?
        };

        let width = (PANEL_W * scale).round() as i32;
        let height = (PANEL_H * scale).round() as i32;
        let x = screen.left + (screen.right - screen.left - width) / 2;
        let y = screen.top + (screen.bottom - screen.top - height) / 2;

        let px = |v: f32| (v * scale).round();
        let preview_left = px(LIST_W + PAD) as i32;
        let preview_top = px(PAD + PREVIEW_HDR_H + 4.0) as i32;
        let preview_right = width - px(PAD) as i32;
        let preview_bottom = height - px(PAD) as i32;

        let headers = (0..entries.len()).map(|_| None).collect();
        // From here on the view owns the window (its `Drop` destroys it).
        std::mem::forget(guard);
        let mut view = Self {
            hwnd,
            target: Some(target),
            thumbnails: Thumbnails::new(hwnd),
            entries,
            selected,
            scroll: 0,
            revealed: false,
            window_rect: RECT {
                left: x,
                top: y,
                right: x + width,
                bottom: y + height,
            },
            scale,
            light,
            list_content: None,
            highlight: None,
            preview_header: None,
            minimized_fallback: None,
            preview_slot: RECT {
                left: preview_left,
                top: preview_top,
                right: preview_right,
                bottom: preview_bottom,
            },
            icons,
            accent: crate::scene::filo_accent(),
            headers,
            highlight_placed: false,
        };

        view.build_tree(gfx, width as f32, height as f32)?;
        // Defer showing by 90 ms so a fast Alt+Tab ping-pong switches without flashing.
        unsafe {
            SetTimer(Some(hwnd), REVEAL_TIMER, REVEAL_DELAY_MS, None);
        }
        Ok(Some(view))
    }

    pub fn reveal(&mut self, gfx: &Gfx) -> Result<()> {
        if self.revealed {
            return Ok(());
        }
        self.revealed = true;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), REVEAL_TIMER);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                self.window_rect.left,
                self.window_rect.top,
                self.window_rect.right - self.window_rect.left,
                self.window_rect.bottom - self.window_rect.top,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        self.update_selection(gfx)
    }

    fn build_tree(&mut self, gfx: &Gfx, width: f32, height: f32) -> Result<()> {
        let c = &gfx.compositor;
        let s = self.scale;
        let px = |v: f32| (v * s).round();

        let look = Look {
            material: Material::Frosted,
            light: self.light,
            glass: true,
        };
        let theme = Theme::for_dock(look, muelle_config::DockStyle::Filo);
        let root = theme.panel(gfx, v2(width, height), px(12.0), s)?;
        let layers = root.Children()?;

        // Vertical hairline separating list and live preview pane
        let divider = c.CreateSpriteVisual()?;
        divider.SetSize(v2(1.0_f32.max(s.round()), height - 2.0 * px(PAD)))?;
        divider.SetOffset(v3(px(LIST_W), px(PAD)))?;
        let div_color = if self.light {
            rgba(0, 0, 0, 22)
        } else {
            rgba(255, 255, 255, 22)
        };
        divider.SetBrush(&c.CreateColorBrushWithColor(div_color)?)?;
        layers.InsertAtTop(&divider)?;

        // Subtle inset surface behind live DWM preview
        let p_bg = c.CreateSpriteVisual()?;
        let pw = (self.preview_slot.right - self.preview_slot.left) as f32;
        let ph = (self.preview_slot.bottom - self.preview_slot.top) as f32;
        p_bg.SetSize(v2(pw, ph))?;
        p_bg.SetOffset(v3(
            self.preview_slot.left as f32,
            self.preview_slot.top as f32,
        ))?;
        let p_clip = c.CreateRoundedRectangleGeometry()?;
        p_clip.SetSize(v2(pw, ph))?;
        p_clip.SetCornerRadius(v2(px(8.0), px(8.0)))?;
        p_bg.SetClip(&c.CreateGeometricClipWithGeometry(&p_clip)?)?;
        p_bg.SetBrush(&c.CreateColorBrushWithColor(if self.light {
            rgba(0, 0, 0, 14)
        } else {
            rgba(0, 0, 0, 88)
        })?)?;
        layers.InsertAtTop(&p_bg)?;

        // Clipped list viewport so >10 windows scroll smoothly.
        let list_vp = c.CreateContainerVisual()?;
        let vp_w = px(LIST_W);
        let vp_h = height - 2.0 * px(PAD);
        list_vp.SetSize(v2(vp_w, vp_h))?;
        list_vp.SetOffset(v3(0.0, px(PAD)))?;
        let vp_clip = c.CreateInsetClip()?;
        list_vp.SetClip(&vp_clip)?;
        let list_content = c.CreateContainerVisual()?;
        let list_children = list_content.Children()?;
        list_vp.Children()?.InsertAtTop(&list_content)?;
        layers.InsertAtTop(&list_vp)?;
        self.list_content = Some(list_content);

        // Sliding selection highlight in the left list
        let row_w = px(LIST_W - 2.0 * PAD);
        let row_h = px(ROW_H - 4.0);
        let highlight = c.CreateContainerVisual()?;
        highlight.SetSize(v2(row_w, row_h))?;
        let h_clip = c.CreateRoundedRectangleGeometry()?;
        h_clip.SetSize(v2(row_w, row_h))?;
        h_clip.SetCornerRadius(v2(px(7.0), px(7.0)))?;
        highlight.SetClip(&c.CreateGeometricClipWithGeometry(&h_clip)?)?;

        let h_fill = c.CreateSpriteVisual()?;
        h_fill.SetRelativeSizeAdjustment(v2(1.0, 1.0))?;
        h_fill.SetBrush(&c.CreateColorBrushWithColor(rgba(self.accent.R, self.accent.G, self.accent.B, 46))?)?;
        highlight.Children()?.InsertAtTop(&h_fill)?;

        let h_bar = c.CreateSpriteVisual()?;
        h_bar.SetSize(v2(px(3.0).max(2.0), row_h - px(12.0)))?;
        h_bar.SetOffset(v3(0.0, px(6.0)))?;
        h_bar.SetBrush(&c.CreateColorBrushWithColor(rgba(self.accent.R, self.accent.G, self.accent.B, 255))?)?;
        highlight.Children()?.InsertAtTop(&h_bar)?;
        list_children.InsertAtTop(&highlight)?;
        self.highlight = Some(highlight);

        // Left list rows (DirectWrite text + crisp icons)
        let ink_main = if self.light { Ink::Dark } else { Ink::Light };
        let icon_side = px(22.0).max(16.0) as u32;
        for (idx, entry) in self.entries.iter().enumerate() {
            let y = idx as f32 * px(ROW_H);
            let row_x = px(PAD);

            if let Some(brush) = self.icons.get(&entry.app_id) {
                let iv = c.CreateSpriteVisual()?;
                iv.SetSize(v2(icon_side as f32, icon_side as f32))?;
                iv.SetOffset(v3(
                    row_x + px(12.0),
                    y + (px(ROW_H - 4.0) - icon_side as f32) / 2.0,
                ))?;
                iv.SetBrush(brush)?;
                list_children.InsertAtTop(&iv)?;
            }

            let text_left = row_x + px(12.0) + icon_side as f32 + px(10.0);
            let max_text_w = (px(LIST_W - PAD) - text_left - px(28.0)).max(40.0);
            if let Ok(lbl) = gfx.text_brush_fitted(&entry.title, s, 12.5, false, ink_main, max_text_w)
            {
                let tv = c.CreateSpriteVisual()?;
                tv.SetSize(v2(lbl.width, lbl.height))?;
                tv.SetOffset(v3(text_left, y + (px(ROW_H - 4.0) - lbl.height) / 2.0))?;
                tv.SetBrush(&lbl.brush)?;
                if entry.minimized {
                    tv.SetOpacity(0.6)?;
                }
                list_children.InsertAtTop(&tv)?;
            }

            if idx < 9
                && let Ok(num) =
                    gfx.text_brush_sized(&(idx + 1).to_string(), s, 10.5, true, ink_main)
            {
                let nv = c.CreateSpriteVisual()?;
                nv.SetSize(v2(num.width, num.height))?;
                nv.SetOffset(v3(
                    px(LIST_W - PAD) - num.width - px(10.0),
                    y + (px(ROW_H - 4.0) - num.height) / 2.0,
                ))?;
                nv.SetBrush(&num.brush)?;
                nv.SetOpacity(0.45)?;
                list_children.InsertAtTop(&nv)?;
            }
        }

        // Dynamic containers for preview header & minimized fallback
        let p_hdr = c.CreateContainerVisual()?;
        p_hdr.SetOffset(v3(px(LIST_W + PAD + 4.0), px(PAD)))?;
        layers.InsertAtTop(&p_hdr)?;
        self.preview_header = Some(p_hdr);

        let min_fb = c.CreateContainerVisual()?;
        min_fb.SetOffset(v3(
            self.preview_slot.left as f32,
            self.preview_slot.top as f32,
        ))?;
        layers.InsertAtTop(&min_fb)?;
        self.minimized_fallback = Some(min_fb);

        if let Some(target) = &self.target {
            target.SetRoot(&root)?;
        }
        Ok(())
    }

    fn update_selection(&mut self, gfx: &Gfx) -> Result<()> {
        let Some(entry) = self.entries.get(self.selected) else {
            return Ok(());
        };
        let s = self.scale;
        let px = |v: f32| (v * s).round();
        let c = &gfx.compositor;
        let ink = if self.light { Ink::Dark } else { Ink::Light };

        // Keep selected row inside the visible window.
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + VISIBLE_ROWS {
            self.scroll = self.selected + 1 - VISIBLE_ROWS;
        }
        if let Some(list_content) = &self.list_content {
            list_content.SetOffset(v3(0.0, -(self.scroll as f32 * px(ROW_H))))?;
        }

        if let Some(highlight) = &self.highlight {
            let target = v3(px(PAD), self.selected as f32 * px(ROW_H));
            if self.highlight_placed {
                // 90 ms on the compositor thread: the slide never waits for us.
                let easing = c.CreateCubicBezierEasingFunction(v2(0.1, 0.9), v2(0.2, 1.0))?;
                let slide = c.CreateVector3KeyFrameAnimation()?;
                slide.InsertKeyFrameWithEasingFunction(1.0, target, &easing)?;
                slide.SetDuration(TimeSpan {
                    Duration: 90 * 10_000,
                })?;
                highlight.StartAnimation(h!("Offset"), &slide)?;
            } else {
                highlight.SetOffset(target)?;
                self.highlight_placed = true;
            }
        }

        // Right-pane header: drawn once per entry, then swapped in and out.
        if let Some(hdr) = &self.preview_header {
            hdr.Children()?.RemoveAll()?;
            if self.headers[self.selected].is_none() {
                let card = c.CreateContainerVisual()?;
                let max_w = (self.preview_slot.right - self.preview_slot.left) as f32;
                if let Ok(t) = gfx.text_brush_fitted(&entry.title, s, 14.0, true, ink, max_w) {
                    let tv = c.CreateSpriteVisual()?;
                    tv.SetSize(v2(t.width, t.height))?;
                    tv.SetOffset(v3(0.0, px(4.0)))?;
                    tv.SetBrush(&t.brush)?;
                    card.Children()?.InsertAtTop(&tv)?;
                }
                let meta = if entry.minimized {
                    format!("{} · Minimizada (se restaurará al soltar)", entry.app_name)
                } else {
                    format!("{} · Tab / 1–9 · Supr cerrar · Esc", entry.app_name)
                };
                if let Ok(sub) = gfx.text_brush_fitted(&meta, s, 11.0, false, ink, max_w) {
                    let sv = c.CreateSpriteVisual()?;
                    sv.SetSize(v2(sub.width, sub.height))?;
                    sv.SetOffset(v3(0.0, px(25.0)))?;
                    sv.SetBrush(&sub.brush)?;
                    sv.SetOpacity(0.58)?;
                    card.Children()?.InsertAtTop(&sv)?;
                }
                self.headers[self.selected] = Some(card);
            }
            if let Some(card) = &self.headers[self.selected] {
                hdr.Children()?.InsertAtTop(card)?;
            }
        }

        // Update huge live DWM thumbnail (only 1 active thumbnail -> 165 Hz effortless!)
        if let Some(min_fb) = &self.minimized_fallback {
            min_fb.Children()?.RemoveAll()?;
            if entry.minimized {
                self.thumbnails.sync(&[]);
                let pw = (self.preview_slot.right - self.preview_slot.left) as f32;
                let ph = (self.preview_slot.bottom - self.preview_slot.top) as f32;
                if let Some(brush) = self.icons.get(&entry.app_id) {
                    let side = px(56.0).max(32.0);
                    let iv = c.CreateSpriteVisual()?;
                    iv.SetSize(v2(side, side))?;
                    iv.SetOffset(v3((pw - side) / 2.0, (ph - side) / 2.0 - px(10.0)))?;
                    iv.SetBrush(brush)?;
                    min_fb.Children()?.InsertAtTop(&iv)?;
                }
            } else {
                self.thumbnails.sync(&[entry.hwnd]);
                self.thumbnails
                    .place_preview_centered(entry.hwnd, self.preview_slot, 255);
            }
        }
        Ok(())
    }

    pub fn step(&mut self, delta: isize, gfx: &Gfx) -> Result<()> {
        if self.entries.is_empty() {
            return Ok(());
        }
        let len = self.entries.len() as isize;
        self.selected = ((self.selected as isize + delta).rem_euclid(len)) as usize;
        if !self.revealed {
            self.reveal(gfx)?;
        } else {
            self.update_selection(gfx)?;
        }
        Ok(())
    }

    pub fn jump(&mut self, index: usize) -> Option<isize> {
        if index < self.entries.len() {
            self.selected = index;
        }
        self.selected_hwnd()
    }

    /// Drops the selected entry (its window was asked to close) and keeps the
    /// switcher open on the next one. Returns `true` when no entry is left.
    pub fn remove_selected(&mut self, gfx: &Gfx) -> Result<bool> {
        if self.selected >= self.entries.len() {
            return Ok(self.entries.is_empty());
        }
        self.entries.remove(self.selected);
        if self.entries.is_empty() {
            return Ok(true);
        }
        // The next entry slides into the same slot; at the end, wrap to the last.
        self.selected = self.selected.min(self.entries.len() - 1);
        // Header cards belong to the old tree: draw them again on demand.
        self.headers = (0..self.entries.len()).map(|_| None).collect();
        self.highlight_placed = false;
        let width = (PANEL_W * self.scale).round();
        let height = (PANEL_H * self.scale).round();
        self.build_tree(gfx, width, height)?;
        self.update_selection(gfx)?;
        Ok(false)
    }

    pub fn selected_hwnd(&self) -> Option<isize> {
        self.entries.get(self.selected).map(|e| e.hwnd)
    }

    /// The list row under a client point, if the point is over a valid row.
    pub fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        let s = self.scale;
        let px = |v: f32| (v * s).round();
        if (x as f32) > px(LIST_W) || (y as f32) < px(PAD) {
            return None;
        }
        let vis = ((y as f32 - px(PAD)) / px(ROW_H)) as usize;
        if vis >= VISIBLE_ROWS {
            return None;
        }
        let idx = self.scroll + vis;
        (idx < self.entries.len()).then_some(idx)
    }

    pub fn hover_point(&mut self, x: i32, y: i32, gfx: &Gfx) -> Result<()> {
        if let Some(idx) = self.row_at(x, y)
            && idx != self.selected
        {
            self.selected = idx;
            self.update_selection(gfx)?;
        }
        Ok(())
    }
}

unsafe extern "system" fn alt_tab_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER if wparam.0 == REVEAL_TIMER => {
            crate::app::alt_tab_reveal();
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            crate::app::alt_tab_hover(x, y);
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            crate::app::alt_tab_hover(x, y);
            set_inactive();
            crate::app::alt_tab_commit();
        }
        WM_MBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            crate::app::alt_tab_hover(x, y);
            crate::app::alt_tab_close_at(x, y);
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) < 0;
            crate::app::alt_tab_step(if delta { 1 } else { -1 });
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    LRESULT(0)
}

fn friendly_app_name(app_id: &str) -> String {
    if let Some(stem) = Path::new(app_id).file_stem().and_then(|s| s.to_str()) {
        let mut chars = stem.chars();
        return match chars.next() {
            Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            None => String::new(),
        };
    }
    app_id.to_owned()
}

const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color {
        A: a,
        R: r,
        G: g,
        B: b,
    }
}

const fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

const fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

#[allow(dead_code)]
fn _icon_placeholder(_: &IconImage) {}
