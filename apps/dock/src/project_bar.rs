//! Proposal G: "Pestañas por proyecto" — edge-to-edge Windows 11 bottom bar
//! with Edge-style project tabs (Todo · Código · Clipping · Sistema), left-dot
//! open app indicators, pinned Task Manager, and 2-line Windows clock.

use std::{
    cell::RefCell,
    collections::HashMap,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use chrono::Local;
use muelle_shell::{
    appbar::{AppBar, Edge},
    launcher,
    system::{primary_monitor, uses_light_theme},
    tracker::{self, WindowTracker},
};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleBitmap,
            CreateCompatibleDC, CreateFontW, CreatePen, CreateSolidBrush, DEFAULT_CHARSET,
            DEFAULT_PITCH, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT,
            DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, Ellipse, EndPaint,
            FW_MEDIUM, FW_NORMAL, FW_SEMIBOLD, FillRect, HBRUSH, HFONT, InvalidateRect,
            OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, RoundRect, SRCCOPY, SelectObject,
            SetBkMode, SetTextColor, TRANSPARENT,
        },
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            LibraryLoader::GetModuleHandleW,
            Threading::GetCurrentThreadId,
        },
        UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
        UI::WindowsAndMessaging::{
            CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DI_NORMAL, DefWindowProcW, DispatchMessageW,
            CopyIcon, DestroyIcon, DrawIconEx, GCLP_HICON, GCLP_HICONSM, GetClassLongPtrW, GetMessageW, HICON,
            HWND_TOPMOST, ICON_BIG, ICON_SMALL, ICON_SMALL2, IDC_ARROW, LoadCursorW, MA_NOACTIVATE,
            KillTimer, MSG, PostThreadMessageW, RegisterClassW, SMTO_ABORTIFHUNG, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
            SendMessageTimeoutW, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, WM_APP,
            WM_ERASEBKGND, WM_GETICON, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT,
            WM_QUIT, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
        },
    },
    core::w,
};

const BAR_HEIGHT: f32 = 40.0;
const REFRESH_TIMER: usize = 1;
const REFRESH_MS: u32 = 350;
/// While the Proyectos style is off the thread only checks the setting.
const IDLE_REFRESH_MS: u32 = 2_000;
/// Id of the bar's thread, for `stop`.
static THREAD_ID: AtomicU32 = AtomicU32::new(0);
const APPBAR_MSG: u32 = WM_APP + 40;
const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Project {
    Todo,
    Codigo,
    Clipping,
    Sistema,
}

impl Project {
    pub const TABS: [Self; 4] = [Self::Todo, Self::Codigo, Self::Clipping, Self::Sistema];
    #[allow(dead_code)]
    pub const COLUMNS: [Self; 3] = [Self::Codigo, Self::Clipping, Self::Sistema];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Todo => "Todo",
            Self::Codigo => "Código",
            Self::Clipping => "Clipping",
            Self::Sistema => "Sistema",
        }
    }

    pub const fn color(self) -> (u8, u8, u8) {
        match self {
            Self::Todo => (110, 116, 242),    // Indigo
            Self::Codigo => (59, 130, 246),   // Blue
            Self::Clipping => (34, 197, 94),  // Green
            Self::Sistema => (245, 158, 11),  // Amber
        }
    }
}

pub fn classify(app_id: &str, title: &str) -> Project {
    let lower = app_id.to_ascii_lowercase();
    let title_l = title.to_ascii_lowercase();
    let stem = Path::new(&lower)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&lower);

    if matches!(
        stem,
        "code"
            | "t3"
            | "t3-code"
            | "t3code"
            | "windowsterminal"
            | "wt"
            | "powershell"
            | "pwsh"
            | "cmd"
            | "cursor"
            | "windsurf"
            | "zed"
            | "antigravity"
            | "devenv"
            | "idea64"
            | "pycharm64"
    ) || lower.contains("windowsterminal")
        || lower.contains("t3")
        || title_l.contains("t3 code")
        || title_l.contains("visual studio")
    {
        return Project::Codigo;
    }

    if matches!(
        stem,
        "chrome"
            | "msedge"
            | "firefox"
            | "brave"
            | "opera"
            | "obsidian"
            | "ace_player"
            | "vlc"
            | "capcut"
            | "scrcpy"
            | "obs64"
            | "spotify"
            | "resolve"
            | "adobe premiere pro"
    ) || lower.contains("chrome")
        || lower.contains("obsidian")
        || lower.contains("capcut")
    {
        return Project::Clipping;
    }

    Project::Sistema
}

/// How long a window without a readable icon waits before asking again.
const ICON_RETRY: Duration = Duration::from_secs(5);

/// A private copy of a window's icon (`CopyIcon`), so the handle stays valid
/// even if the app destroys its own; destroyed when the entry is dropped.
struct IconEntry {
    icon: Option<HICON>,
    at: Instant,
}

impl IconEntry {
    fn read(hwnd: HWND) -> Self {
        Self {
            icon: window_icon(hwnd),
            at: Instant::now(),
        }
    }

    /// `None` entries are retried after `ICON_RETRY`; found icons are kept.
    fn expired(&self) -> bool {
        self.icon.is_none() && self.at.elapsed() >= ICON_RETRY
    }
}

impl Drop for IconEntry {
    fn drop(&mut self) {
        if let Some(icon) = self.icon.take() {
            // SAFETY: The handle is our own copy made by `CopyIcon`.
            unsafe {
                let _ = DestroyIcon(icon);
            }
        }
    }
}

#[derive(Clone)]
struct AppItem {
    hwnd: Option<isize>,
    launch_id: Option<&'static str>,
    label: String,
    project: Project,
    icon: Option<HICON>,
    focused: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit {
    Start,
    Tab(Project),
    App(usize),
    TaskMgr,
    Clock,
}

struct BarState {
    hwnd: HWND,
    appbar: Option<AppBar>,
    active_tab: Project,
    items: Vec<AppItem>,
    counts: [usize; 4],
    rects: Vec<(RECT, Hit)>,
    hovered: Option<Hit>,
    scale: f32,
    light: bool,
    visible: bool,
    screen: RECT,
    /// Kept between refreshes so the app ids stay cached.
    tracker: WindowTracker,
    /// Window icons by window: `WM_GETICON` blocks for up to 30 ms each.
    icons: HashMap<isize, IconEntry>,
    /// Whether `TrackMouseEvent(TME_LEAVE)` is armed for the pointer.
    tracking: bool,
    /// Whether the timer runs at `REFRESH_MS` (true) or `IDLE_REFRESH_MS`.
    fast: bool,
    /// What the last paint showed, to skip repaints that would not change.
    painted: Option<String>,
}

thread_local! {
    static BAR: RefCell<Option<BarState>> = const { RefCell::new(None) };
}

/// Set by `stop`; the thread checks it right after publishing its id, so a
/// `stop` that races with a still-starting thread is not lost.
static STOPPING: AtomicBool = AtomicBool::new(false);
static HANDLE: Mutex<Option<thread::JoinHandle<()>>> = Mutex::new(None);

/// Ends the bar's thread: its message loop stops, the AppBar space is
/// returned (`ABM_REMOVE`) and COM is released. Waits (up to 2 s) for the
/// thread so the AppBar is really released before the process exits.
#[allow(dead_code)]
pub fn stop() {
    STOPPING.store(true, Ordering::SeqCst);
    let thread = THREAD_ID.swap(0, Ordering::SeqCst);
    if thread != 0 {
        // SAFETY: Posting a scalar message to a thread queue created by `run_thread`.
        unsafe {
            let _ = PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
    let handle = HANDLE.lock().ok().and_then(|mut guard| guard.take());
    if let Some(handle) = handle {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !handle.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if handle.is_finished() {
            let _ = handle.join();
        }
        // Otherwise the handle is dropped (detached) so the exit never hangs.
    }
}

pub fn start() {
    STOPPING.store(false, Ordering::SeqCst);
    if let Ok(handle) = thread::Builder::new()
        .name("muelle-project-bar".into())
        .spawn(run_thread)
        && let Ok(mut guard) = HANDLE.lock()
    {
        *guard = Some(handle);
    }
}

fn run_thread() {
    // The tracker identifies Store apps through the shell's property store,
    // which needs COM on this thread.
    // SAFETY: Paired with `CoUninitialize` at the end of the thread.
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    run_bar();
    if com {
        // SAFETY: Balances the successful `CoInitializeEx` above.
        unsafe { CoUninitialize() };
    }
}

fn run_bar() {
    let Ok(hwnd) = create_window() else {
        return;
    };
    BAR.with(|cell| {
        *cell.borrow_mut() = Some(BarState {
            hwnd,
            appbar: None,
            active_tab: Project::Todo,
            items: Vec::new(),
            counts: [0; 4],
            rects: Vec::new(),
            hovered: None,
            scale: 1.0,
            light: false,
            visible: false,
            screen: RECT::default(),
            tracker: WindowTracker::default(),
            icons: HashMap::new(),
            tracking: false,
            fast: true,
            painted: None,
        });
    });

    // SAFETY: A timer on our own window; the first tick may slow it down.
    unsafe {
        SetTimer(Some(hwnd), REFRESH_TIMER, REFRESH_MS, None);
        THREAD_ID.store(GetCurrentThreadId(), Ordering::SeqCst);
    }

    let mut msg = MSG::default();
    unsafe {
        // A `stop` that ran before the id was published has nothing to post to.
        while !STOPPING.load(Ordering::SeqCst) && GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = KillTimer(Some(hwnd), REFRESH_TIMER);
    }
    // Dropping the state releases the AppBar (ABM_REMOVE) on this thread.
    let state = BAR.with(|cell| cell.borrow_mut().take());
    drop(state);
    // SAFETY: The window belongs to this thread.
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
    }
}

fn create_window() -> windows::core::Result<HWND> {
    let instance = unsafe { GetModuleHandleW(None)? };
    let class_name = w!("MuelleProjectBarG");
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: instance.into(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&wc);
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("Muelle Proyectos"),
            WS_POPUP,
            0,
            0,
            100,
            40,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER if wparam.0 == REFRESH_TIMER => {
            BAR.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.sync();
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            BAR.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    if !state.tracking {
                        let mut track = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: state.hwnd,
                            dwHoverTime: 0,
                        };
                        // SAFETY: `track` describes our live window.
                        state.tracking = unsafe { TrackMouseEvent(&mut track) }.is_ok();
                    }
                    state.on_hover(x, y);
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            BAR.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.tracking = false;
                    if state.hovered.take().is_some() {
                        unsafe {
                            let _ = InvalidateRect(Some(state.hwnd), None, false);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let action = BAR.with(|cell| {
                cell.borrow_mut()
                    .as_mut()
                    .and_then(|state| state.on_click(x, y))
            });
            if let Some(act) = action {
                match act {
                    ClickAction::Start => launcher::open_start_menu(),
                    ClickAction::Clock => launcher::open_notifications(),
                    ClickAction::Activate(hwnd) => launcher::activate(&[hwnd]),
                    ClickAction::Launch(id) => {
                        let _ = launcher::open(id);
                    }
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            BAR.with(|cell| {
                if let Some(state) = cell.borrow().as_ref() {
                    state.paint();
                }
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

enum ClickAction {
    Start,
    Clock,
    Activate(isize),
    Launch(&'static str),
}

impl BarState {
    /// Sets the refresh period: fast while the bar shows, slow while it only
    /// waits for the Proyectos style to be turned on.
    fn set_fast(&mut self, fast: bool) {
        if self.fast != fast {
            self.fast = fast;
            let ms = if fast { REFRESH_MS } else { IDLE_REFRESH_MS };
            // SAFETY: Re-arms the timer of our own window.
            unsafe {
                SetTimer(Some(self.hwnd), REFRESH_TIMER, ms, None);
            }
        }
    }

    fn sync(&mut self) {
        let should_show = crate::appearance::is_proyectos();
        self.set_fast(should_show);
        if !should_show {
            self.icons.clear();
            self.painted = None;
            if self.visible {
                self.visible = false;
                self.appbar = None;
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
            }
            return;
        }

        let Some(monitor) = primary_monitor() else {
            return;
        };
        let fullscreen = tracker::screen_is_covered_by_fullscreen(monitor.screen);
        if fullscreen {
            if self.visible {
                self.visible = false;
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
            }
            return;
        }

        self.scale = monitor.scale;
        self.light = uses_light_theme();
        let height = (BAR_HEIGHT * self.scale).round() as i32;
        let width = monitor.screen.right - monitor.screen.left;
        let x = monitor.screen.left;
        let y = monitor.screen.bottom - height;

        if !self.visible || self.screen != monitor.screen {
            self.painted = None;
            self.screen = monitor.screen;
            if self.appbar.is_none() {
                self.appbar = AppBar::register(self.hwnd, APPBAR_MSG);
            }
            if let Some(ab) = &mut self.appbar {
                ab.reserve(Edge::Bottom, monitor.screen, height);
            }
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    x,
                    y,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
            self.visible = true;
        }

        // Refresh open windows
        let windows = self.tracker.list();
        let fg = tracker::foreground_window();

        let mut counts = [0usize; 4];
        let mut items = Vec::new();
        let mut seen = Vec::with_capacity(windows.len());

        for w in windows {
            let title = tracker::title(w.hwnd);
            if title.trim().is_empty() {
                continue;
            }
            let proj = classify(&w.app_id, &title);
            counts[0] += 1;
            counts[proj as usize] += 1;
            if self.active_tab == Project::Todo || self.active_tab == proj {
                items.push(AppItem {
                    hwnd: Some(w.hwnd),
                    launch_id: None,
                    label: short_label(&w.app_id, &title),
                    project: proj,
                    icon: {
                        let hwnd = HWND(w.hwnd as *mut _);
                        let entry = self
                            .icons
                            .entry(w.hwnd)
                            .or_insert_with(|| IconEntry::read(hwnd));
                        if entry.expired() {
                            *entry = IconEntry::read(hwnd);
                        }
                        entry.icon
                    },
                    focused: w.hwnd == fg,
                });
            }
            seen.push(w.hwnd);
        }
        // Forget the icons of windows that are gone.
        self.icons.retain(|hwnd, _| seen.contains(hwnd));

        // Always keep Explorer & Task Manager quick-accessible if not already listed
        let has_explorer = items
            .iter()
            .any(|i| i.label.eq_ignore_ascii_case("Explorer") || i.label == "Explorador");
        if !has_explorer && (self.active_tab == Project::Todo || self.active_tab == Project::Sistema)
        {
            items.push(AppItem {
                hwnd: None,
                launch_id: Some("c:\\windows\\explorer.exe"),
                label: "Explorador".into(),
                project: Project::Sistema,
                icon: None,
                focused: false,
            });
        }

        self.counts = counts;
        self.items = items;
        self.compute_layout(width, height);
        // Repaint only when what is drawn changed (the clock changes by the
        // minute); hover and clicks invalidate on their own.
        let signature = self.signature();
        if self.painted.as_ref() != Some(&signature) {
            self.painted = Some(signature);
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn signature(&self) -> String {
        use std::fmt::Write as _;
        let mut text = format!(
            "{:?}|{:?}|{}|{}|{}|{:?}|",
            self.active_tab,
            self.counts,
            self.scale,
            self.light,
            Local::now().format("%H:%M"),
            self.screen.right - self.screen.left,
        );
        for item in &self.items {
            let _ = write!(
                text,
                "{:?}/{}/{}/{};",
                item.hwnd,
                item.label,
                item.focused,
                item.icon.is_some()
            );
        }
        text
    }

    fn compute_layout(&mut self, width: i32, height: i32) {
        self.rects.clear();
        let s = self.scale;
        let pad = (8.0 * s).round() as i32;
        let mut cursor_x = pad;

        // Start button
        let start_w = (34.0 * s).round() as i32;
        self.rects.push((
            RECT {
                left: cursor_x,
                top: (5.0 * s).round() as i32,
                right: cursor_x + start_w,
                bottom: height - (5.0 * s).round() as i32,
            },
            Hit::Start,
        ));
        cursor_x += start_w + (6.0 * s).round() as i32;

        // Project tabs
        let tab_top = (6.0 * s).round() as i32;
        for tab in Project::TABS {
            let text_w = match tab {
                Project::Todo => 72.0,
                Project::Codigo => 86.0,
                Project::Clipping => 94.0,
                Project::Sistema => 90.0,
            };
            let tw = (text_w * s).round() as i32;
            self.rects.push((
                RECT {
                    left: cursor_x,
                    top: tab_top,
                    right: cursor_x + tw,
                    bottom: height,
                },
                Hit::Tab(tab),
            ));
            cursor_x += tw + (4.0 * s).round() as i32;
        }

        cursor_x += (12.0 * s).round() as i32;

        // Right-side fixed area: Clock + TaskMgr button
        let clock_w = (82.0 * s).round() as i32;
        let tm_w = (86.0 * s).round() as i32;
        let right_limit = width - pad - clock_w - tm_w - (14.0 * s).round() as i32;

        // App items
        let app_w = (124.0 * s).round() as i32;
        for idx in 0..self.items.len() {
            if cursor_x + app_w > right_limit {
                break;
            }
            self.rects.push((
                RECT {
                    left: cursor_x,
                    top: (5.0 * s).round() as i32,
                    right: cursor_x + app_w,
                    bottom: height - (5.0 * s).round() as i32,
                },
                Hit::App(idx),
            ));
            cursor_x += app_w + (4.0 * s).round() as i32;
        }

        // TaskMgr pinned button (right)
        let tm_left = width - pad - clock_w - (8.0 * s).round() as i32 - tm_w;
        self.rects.push((
            RECT {
                left: tm_left,
                top: (6.0 * s).round() as i32,
                right: tm_left + tm_w,
                bottom: height - (6.0 * s).round() as i32,
            },
            Hit::TaskMgr,
        ));

        // Clock (far right)
        self.rects.push((
            RECT {
                left: width - pad - clock_w,
                top: (3.0 * s).round() as i32,
                right: width - pad,
                bottom: height - (3.0 * s).round() as i32,
            },
            Hit::Clock,
        ));
    }

    fn hit_test(&self, x: i32, y: i32) -> Option<Hit> {
        self.rects
            .iter()
            .find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
            .map(|(_, h)| *h)
    }

    fn on_hover(&mut self, x: i32, y: i32) {
        let hit = self.hit_test(x, y);
        if hit != self.hovered {
            self.hovered = hit;
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn on_click(&mut self, x: i32, y: i32) -> Option<ClickAction> {
        match self.hit_test(x, y)? {
            Hit::Start => Some(ClickAction::Start),
            Hit::Clock => Some(ClickAction::Clock),
            Hit::TaskMgr => Some(ClickAction::Launch("c:\\windows\\system32\\taskmgr.exe")),
            Hit::Tab(tab) => {
                self.active_tab = tab;
                self.sync();
                None
            }
            Hit::App(idx) => {
                let item = self.items.get(idx)?;
                if let Some(hwnd) = item.hwnd {
                    Some(ClickAction::Activate(hwnd))
                } else {
                    item.launch_id.map(ClickAction::Launch)
                }
            }
        }
    }

    fn paint(&self) {
        let mut ps = PAINTSTRUCT::default();
        let hdc = unsafe { BeginPaint(self.hwnd, &mut ps) };
        if hdc.is_invalid() {
            return;
        }
        let width = (ps.rcPaint.right - ps.rcPaint.left).max(1);
        let height = (ps.rcPaint.bottom - ps.rcPaint.top).max(1);
        let s = self.scale;

        unsafe {
            let mem_dc = CreateCompatibleDC(Some(hdc));
            let bmp = CreateCompatibleBitmap(hdc, width, height);
            let old_bmp = SelectObject(mem_dc, bmp.into());

            let (bg, hair, tab_bg, tab_act, app_focus, app_hov, text_main, text_muted) =
                if self.light {
                    (
                        rgb(242, 243, 246),
                        rgb(212, 214, 222),
                        rgb(230, 231, 236),
                        rgb(255, 255, 255),
                        rgb(225, 228, 238),
                        rgb(234, 236, 242),
                        rgb(22, 23, 28),
                        rgb(94, 98, 112),
                    )
                } else {
                    (
                        rgb(26, 27, 33),
                        rgb(48, 50, 62),
                        rgb(20, 21, 26),
                        rgb(38, 41, 54),
                        rgb(42, 45, 58),
                        rgb(34, 36, 46),
                        rgb(236, 237, 242),
                        rgb(148, 152, 166),
                    )
                };

            let bg_brush = CreateSolidBrush(bg);
            FillRect(
                mem_dc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: width,
                    bottom: height,
                },
                bg_brush,
            );
            let _ = DeleteObject(bg_brush.into());

            // Top 1px hairline
            let hair_brush = CreateSolidBrush(hair);
            FillRect(
                mem_dc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: width,
                    bottom: 1,
                },
                hair_brush,
            );
            let _ = DeleteObject(hair_brush.into());

            let _ = SetBkMode(mem_dc, TRANSPARENT);
            let font_sm = make_font((12.0 * s).round() as i32, FW_MEDIUM.0 as i32);
            let font_bold = make_font((12.0 * s).round() as i32, FW_SEMIBOLD.0 as i32);
            let font_tiny = make_font((10.0 * s).round() as i32, FW_NORMAL.0 as i32);
            let old_font = SelectObject(mem_dc, font_sm.into());

            for &(r, hit) in &self.rects {
                let is_hov = self.hovered == Some(hit);
                match hit {
                    Hit::Start => {
                        if is_hov {
                            fill_rounded(mem_dc, r, (5.0 * s).round() as i32, app_hov, hair);
                        }
                        SelectObject(mem_dc, font_bold.into());
                        SetTextColor(mem_dc, rgb(96, 165, 250));
                        let mut tr = r;
                        draw_str(
                            mem_dc,
                            "⊞",
                            &mut tr,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                    }
                    Hit::Tab(tab) => {
                        let active = tab == self.active_tab;
                        let (cr, cg, cb) = tab.color();
                        let fill = if active {
                            tab_act
                        } else if is_hov {
                            app_hov
                        } else {
                            tab_bg
                        };
                        let border = if active { rgb(cr, cg, cb) } else { hair };
                        fill_tab(mem_dc, r, (5.0 * s).round() as i32, fill, border);

                        // Project color dot
                        let dot_d = (7.0 * s).round() as i32;
                        let dx = r.left + (9.0 * s).round() as i32;
                        let dy = r.top + ((r.bottom - r.top) - dot_d) / 2;
                        draw_dot(mem_dc, dx, dy, dot_d, rgb(cr, cg, cb));

                        SelectObject(mem_dc, if active { font_bold } else { font_sm }.into());
                        SetTextColor(mem_dc, if active { text_main } else { text_muted });
                        let count = self.counts[tab as usize];
                        let label = format!("{} · {}", tab.label(), count);
                        let mut tr = RECT {
                            left: dx + dot_d + (6.0 * s).round() as i32,
                            top: r.top,
                            right: r.right - (6.0 * s).round() as i32,
                            bottom: r.bottom,
                        };
                        draw_str(
                            mem_dc,
                            &label,
                            &mut tr,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                        );
                    }
                    Hit::App(idx) => {
                        if let Some(item) = self.items.get(idx) {
                            if item.focused || is_hov {
                                let fill = if item.focused { app_focus } else { app_hov };
                                fill_rounded(mem_dc, r, (5.0 * s).round() as i32, fill, fill);
                            }
                            let (cr, cg, cb) = item.project.color();
                            // Left-side 4px indicator dot for running windows
                            let dot_d = (5.0 * s).round() as i32;
                            let dx = r.left + (7.0 * s).round() as i32;
                            let dy = r.top + ((r.bottom - r.top) - dot_d) / 2;
                            if item.hwnd.is_some() {
                                draw_dot(mem_dc, dx, dy, dot_d, rgb(cr, cg, cb));
                            }

                            let icon_s = (18.0 * s).round() as i32;
                            let ix = dx + dot_d + (6.0 * s).round() as i32;
                            let iy = r.top + ((r.bottom - r.top) - icon_s) / 2;
                            if let Some(icon) = item.icon {
                                let _ = DrawIconEx(
                                    mem_dc,
                                    ix,
                                    iy,
                                    icon,
                                    icon_s,
                                    icon_s,
                                    0,
                                    Some(HBRUSH::default()),
                                    DI_NORMAL,
                                );
                            }

                            SelectObject(
                                mem_dc,
                                if item.focused { font_bold } else { font_sm }.into(),
                            );
                            SetTextColor(mem_dc, if item.focused { text_main } else { text_muted });
                            let mut tr = RECT {
                                left: ix + icon_s + (6.0 * s).round() as i32,
                                top: r.top,
                                right: r.right - (6.0 * s).round() as i32,
                                bottom: r.bottom,
                            };
                            draw_str(
                                mem_dc,
                                &item.label,
                                &mut tr,
                                DT_LEFT
                                    | DT_VCENTER
                                    | DT_SINGLELINE
                                    | DT_END_ELLIPSIS
                                    | DT_NOPREFIX,
                            );
                        }
                    }
                    Hit::TaskMgr => {
                        let fill = if is_hov { app_focus } else { tab_bg };
                        fill_rounded(mem_dc, r, (5.0 * s).round() as i32, fill, hair);
                        SelectObject(mem_dc, font_sm.into());
                        SetTextColor(mem_dc, text_main);
                        let mut tr = r;
                        draw_str(
                            mem_dc,
                            "⚡ Tareas",
                            &mut tr,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                    }
                    Hit::Clock => {
                        if is_hov {
                            fill_rounded(mem_dc, r, (5.0 * s).round() as i32, app_hov, app_hov);
                        }
                        let now = Local::now();
                        let time_str = now.format("%H:%M").to_string();
                        let date_str = now.format("%d/%m/%Y").to_string();
                        let mid = r.top + (r.bottom - r.top) / 2;

                        SelectObject(mem_dc, font_bold.into());
                        SetTextColor(mem_dc, text_main);
                        let mut t1 = RECT {
                            left: r.left,
                            top: r.top,
                            right: r.right - (6.0 * s).round() as i32,
                            bottom: mid + (1.0 * s).round() as i32,
                        };
                        draw_str(
                            mem_dc,
                            &time_str,
                            &mut t1,
                            DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );

                        SelectObject(mem_dc, font_tiny.into());
                        SetTextColor(mem_dc, text_muted);
                        let mut t2 = RECT {
                            left: r.left,
                            top: mid - (1.0 * s).round() as i32,
                            right: r.right - (6.0 * s).round() as i32,
                            bottom: r.bottom,
                        };
                        draw_str(
                            mem_dc,
                            &date_str,
                            &mut t2,
                            DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                    }
                }
            }

            let _ = SelectObject(mem_dc, old_font);
            let _ = DeleteObject(font_sm.into());
            let _ = DeleteObject(font_bold.into());
            let _ = DeleteObject(font_tiny.into());

            let _ = BitBlt(hdc, 0, 0, width, height, Some(mem_dc), 0, 0, SRCCOPY);
            let _ = SelectObject(mem_dc, old_bmp);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem_dc);
            let _ = EndPaint(self.hwnd, &ps);
        }
    }
}

fn short_label(app_id: &str, title: &str) -> String {
    if let Some(stem) = Path::new(app_id).file_stem().and_then(|s| s.to_str()) {
        let lower = stem.to_ascii_lowercase();
        return match lower.as_str() {
            "windowsterminal" | "wt" => "Terminal".into(),
            "explorer" => "Explorador".into(),
            "taskmgr" => "Tareas".into(),
            "msedge" => "Edge".into(),
            "chrome" => "Chrome".into(),
            "obsidian" => "Obsidian".into(),
            "code" => "VS Code".into(),
            _ => {
                let mut chars = stem.chars();
                match chars.next() {
                    Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
                    None => title.to_owned(),
                }
            }
        };
    }
    title.to_owned()
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16))
}

unsafe fn fill_rounded(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    r: RECT,
    radius: i32,
    fill: COLORREF,
    border: COLORREF,
) {
    unsafe {
        let brush = CreateSolidBrush(fill);
        let pen = CreatePen(PS_SOLID, 1, border);
        let old_b = SelectObject(hdc, brush.into());
        let old_p = SelectObject(hdc, pen.into());
        let _ = RoundRect(hdc, r.left, r.top, r.right, r.bottom, radius * 2, radius * 2);
        let _ = SelectObject(hdc, old_b);
        let _ = SelectObject(hdc, old_p);
        let _ = DeleteObject(brush.into());
        let _ = DeleteObject(pen.into());
    }
}

unsafe fn fill_tab(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    r: RECT,
    radius: i32,
    fill: COLORREF,
    border: COLORREF,
) {
    unsafe {
        let brush = CreateSolidBrush(fill);
        let pen = CreatePen(PS_SOLID, 1, border);
        let old_b = SelectObject(hdc, brush.into());
        let old_p = SelectObject(hdc, pen.into());
        // Extend bottom past the window edge so bottom corners stay square (0px)
        let _ = RoundRect(
            hdc,
            r.left,
            r.top,
            r.right,
            r.bottom + radius * 2,
            radius * 2,
            radius * 2,
        );
        let _ = SelectObject(hdc, old_b);
        let _ = SelectObject(hdc, old_p);
        let _ = DeleteObject(brush.into());
        let _ = DeleteObject(pen.into());
    }
}

unsafe fn draw_dot(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    x: i32,
    y: i32,
    d: i32,
    color: COLORREF,
) {
    unsafe {
        let brush = CreateSolidBrush(color);
        let pen = CreatePen(PS_SOLID, 1, color);
        let old_b = SelectObject(hdc, brush.into());
        let old_p = SelectObject(hdc, pen.into());
        let _ = Ellipse(hdc, x, y, x + d, y + d);
        let _ = SelectObject(hdc, old_b);
        let _ = SelectObject(hdc, old_p);
        let _ = DeleteObject(brush.into());
        let _ = DeleteObject(pen.into());
    }
}

unsafe fn make_font(height: i32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            u32::from(DEFAULT_PITCH.0),
            w!("Segoe UI Variable Display"),
        )
    }
}

unsafe fn draw_str(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    text: &str,
    rect: &mut RECT,
    flags: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT,
) {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let _ = DrawTextW(hdc, &mut wide, rect, flags);
    }
}

/// Reads the window's icon and returns a private copy the caller must destroy.
fn window_icon(hwnd: HWND) -> Option<HICON> {
    let shared = shared_window_icon(hwnd)?;
    // SAFETY: `shared` was just read from the window; the copy is independent.
    unsafe { CopyIcon(shared).ok() }
}

fn shared_window_icon(hwnd: HWND) -> Option<HICON> {
    unsafe {
        for kind in [ICON_SMALL2, ICON_SMALL, ICON_BIG] {
            let mut result: usize = 0;
            let ok = SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                WPARAM(kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                30,
                Some(&mut result),
            );
            if ok.0 != 0 && result != 0 {
                return Some(HICON(result as *mut _));
            }
        }
        let class_icon = GetClassLongPtrW(hwnd, GCLP_HICONSM);
        if class_icon != 0 {
            return Some(HICON(class_icon as *mut _));
        }
        let class_big = GetClassLongPtrW(hwnd, GCLP_HICON);
        if class_big != 0 {
            return Some(HICON(class_big as *mut _));
        }
    }
    None
}
