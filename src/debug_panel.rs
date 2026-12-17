//! 赌徒职业工坊轻量版调试伴生浮窗（Win32 分层窗口 + Direct2D + DirectWrite，零 DX12 Hook / 零硬编码 RVA）。
//! 仅在检测到 `tower-options.ini` 启用 `debug=1` 或存在 `tower-debug.enable` 时启动；
//! 跟随宿主 `key.debug`（默认 `Delete`）同步开关，亦支持 `Ctrl+F9` 独立开关。

use std::collections::VecDeque;
use std::ffi::c_void;
use std::mem::size_of;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::ptr::write_bytes;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1CreateFactory, ID2D1Brush, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    ClientToScreen, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
    HDC, SelectObject,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameW, GetModuleHandleExW, GetModuleHandleW,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows, GWL_EXSTYLE,
    GetClientRect, GetForegroundWindow, GetWindowLongW, GetWindowThreadProcessId, HTCLIENT,
    HWND_TOPMOST, IsIconic, IsWindow, IsWindowVisible, MA_NOACTIVATE, MSG, PM_REMOVE,
    PeekMessageW, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow, TranslateMessage, ULW_ALPHA,
    UpdateLayeredWindow, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, w};
use windows_numerics::Vector2;

unsafe extern "system" {
    fn GetAsyncKeyState(vkey: i32) -> i16;
}

const VK_CONTROL: i32 = 0x11;
const VK_DELETE: u16 = 0x2E;
const VK_F9: i32 = 0x78;

const PANEL_BASE_W: f32 = 368.0;
const PANEL_BASE_H: f32 = 500.0;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DebugPanelSnapshot {
    pub run_active: bool,
    pub is_gambler: bool,
    pub in_combat: bool,
    pub held_runes: u32,
    pub chip_pct: u32,
    pub earned_runes: u64,
    pub ledger_pct: u32,
    pub ember_flags: u32,
    pub last_face: u8,
    pub last_mult_bps: u32,
    pub pity_streak: u8,
    pub coin_used: bool,
    pub forced_face: u8,
    pub patches_hook_ok: bool,
    pub patches_used: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DebugCommand {
    SetForcedFace(u8),
    GrantEmber(&'static str),
    GrantAllEmbers,
    TriggerFateTable,
    ResetPatchesFateNode,
    SetEarnedRunes(u64),
    AddEarnedRunes(u64),
    AddRunes(u32),
    ClearRunes,
    ResetPityAndCoin,
}

#[derive(Clone, Copy)]
enum PanelAction {
    Close,
    Command(DebugCommand),
}

struct PanelButton {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    label: String,
    active: bool,
    action: PanelAction,
}

static SNAPSHOT: OnceLock<Mutex<DebugPanelSnapshot>> = OnceLock::new();
static COMMANDS: OnceLock<Mutex<VecDeque<DebugCommand>>> = OnceLock::new();
static STARTED: AtomicBool = AtomicBool::new(false);
static PANEL_OPEN: AtomicBool = AtomicBool::new(false);
static HOVER_INDEX: AtomicI32 = AtomicI32::new(-1);
static LAST_SCALE_BITS: OnceLock<Mutex<(f32, DebugPanelSnapshot)>> = OnceLock::new();

fn snap_slot() -> &'static Mutex<DebugPanelSnapshot> {
    SNAPSHOT.get_or_init(|| Mutex::new(DebugPanelSnapshot::default()))
}

fn cmd_slot() -> &'static Mutex<VecDeque<DebugCommand>> {
    COMMANDS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn layout_cache() -> &'static Mutex<(f32, DebugPanelSnapshot)> {
    LAST_SCALE_BITS.get_or_init(|| Mutex::new((1.0, DebugPanelSnapshot::default())))
}

pub(crate) fn update(next: DebugPanelSnapshot) {
    if let Ok(mut slot) = snap_slot().lock()
        && *slot != next
    {
        *slot = next;
    }
}

pub(crate) fn take_commands() -> Vec<DebugCommand> {
    cmd_slot()
        .lock()
        .map(|mut q| q.drain(..).collect())
        .unwrap_or_default()
}

fn push_command(cmd: DebugCommand) {
    if let Ok(mut q) = cmd_slot().lock()
        && q.len() < 32
    {
        q.push_back(cmd);
    }
}

fn parse_vk(name: &str) -> Option<u16> {
    let key = name.trim().to_ascii_lowercase();
    match key.as_str() {
        "delete" | "del" => Some(0x2E),
        "insert" | "ins" => Some(0x2D),
        "home" => Some(0x24),
        "end" => Some(0x23),
        "pageup" | "pgup" => Some(0x21),
        "pagedown" | "pgdn" => Some(0x22),
        "f1" => Some(0x70),
        "f2" => Some(0x71),
        "f3" => Some(0x72),
        "f4" => Some(0x73),
        "f5" => Some(0x74),
        "f6" => Some(0x75),
        "f7" => Some(0x76),
        "f8" => Some(0x77),
        "f9" => Some(0x78),
        "f10" => Some(0x79),
        "f11" => Some(0x7A),
        "f12" => Some(0x7B),
        _ => None,
    }
}

pub fn parse_debug_ini(content: &str) -> (bool, u16) {
    let mut enabled = false;
    let mut vk = VK_DELETE;
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        if key == "debug" {
            enabled = matches!(val.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on");
        } else if key == "key.debug"
            && let Some(parsed) = parse_vk(val)
        {
            vk = parsed;
        }
    }
    (enabled, vk)
}

fn module_dir() -> Option<PathBuf> {
    let mut hmod = windows::Win32::Foundation::HMODULE::default();
    let addr = module_dir as *const () as usize;
    let ok = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(addr as *const u16),
            &mut hmod,
        )
    };
    if ok.is_err() || hmod.0.is_null() {
        return None;
    }
    let mut buf = [0u16; 1024];
    let len = unsafe { GetModuleFileNameW(Some(hmod), &mut buf) } as usize;
    if len == 0 {
        return None;
    }
    let path = PathBuf::from(String::from_utf16_lossy(&buf[..len.min(buf.len())]));
    path.parent().map(Path::to_path_buf)
}

fn detect_debug_config() -> (bool, u16) {
    let mut enabled = false;
    let mut vk = VK_DELETE;

    if let Some(dir) = module_dir() {
        for ancestor in dir.ancestors().take(4) {
            if ancestor.join("tower-debug.enable").exists() {
                enabled = true;
            }
            let ini = ancestor.join("tower-options.ini");
            if let Ok(content) = std::fs::read_to_string(&ini) {
                let (ini_enabled, ini_vk) = parse_debug_ini(&content);
                if ini_enabled {
                    enabled = true;
                }
                vk = ini_vk;
                break;
            }
        }
    }

    let log_dir = std::env::var_os("ERDTREE_TOWER_LOG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    if log_dir.join("tower-debug.enable").exists() {
        enabled = true;
    }

    (enabled, vk)
}

fn build_buttons(snap: &DebugPanelSnapshot, s: f32) -> Vec<PanelButton> {
    let mut buttons = Vec::with_capacity(24);
    buttons.push(PanelButton {
        x: (PANEL_BASE_W - 32.0) * s,
        y: 8.0 * s,
        w: 22.0 * s,
        h: 22.0 * s,
        label: "×".to_owned(),
        active: false,
        action: PanelAction::Close,
    });

    // 骰子点数锁定 (7 格: 随机 + 1..=6)
    let gap = 4.0 * s;
    let face_w = ((PANEL_BASE_W - 24.0) * s - gap * 6.0) / 7.0;
    let face_y = 152.0 * s;
    for face in 0..=6u8 {
        buttons.push(PanelButton {
            x: 12.0 * s + f32::from(face) * (face_w + gap),
            y: face_y,
            w: face_w,
            h: 24.0 * s,
            label: if face == 0 {
                "随机".to_owned()
            } else {
                format!("{face}点")
            },
            active: snap.forced_face == face,
            action: PanelAction::Command(DebugCommand::SetForcedFace(face)),
        });
    }

    // 7 枚赌徒专属余烬 + 一键全发
    let embers: [(&str, &str, u32); 7] = [
        ("双面硬币", crate::ID_EMBER_DOUBLE_COIN, crate::BIT_DOUBLE_COIN),
        ("庄家抽水", crate::ID_EMBER_HOUSE_CUT, crate::BIT_HOUSE_CUT),
        ("出千", crate::ID_EMBER_LOADED_DICE, crate::BIT_LOADED_DICE),
        ("孤注一掷", crate::ID_EMBER_ALL_IN, crate::BIT_ALL_IN),
        ("削尖骰角", crate::ID_EMBER_SHARP_EDGES, crate::BIT_SHARP_EDGES),
        ("贪婪庄家", crate::ID_EMBER_HIGH_ROLLER, crate::BIT_HIGH_ROLLER),
        ("黄金账簿", crate::ID_EMBER_GOLDEN_LEDGER, crate::BIT_GOLDEN_LEDGER),
    ];
    let col_gap = 8.0 * s;
    let col_w = ((PANEL_BASE_W - 24.0) * s - col_gap) / 2.0;
    for (idx, (name, id, bit)) in embers.into_iter().enumerate() {
        let row = (idx / 2) as f32;
        let col = (idx % 2) as f32;
        let owned = (snap.ember_flags & bit) != 0;
        buttons.push(PanelButton {
            x: 12.0 * s + col * (col_w + col_gap),
            y: (206.0 + row * 28.0) * s,
            w: col_w,
            h: 24.0 * s,
            label: if owned {
                format!("✓ {name}")
            } else {
                format!("+ {name}")
            },
            active: owned,
            action: PanelAction::Command(DebugCommand::GrantEmber(id)),
        });
    }
    buttons.push(PanelButton {
        x: 12.0 * s + col_w + col_gap,
        y: (206.0 + 3.0 * 28.0) * s,
        w: col_w,
        h: 24.0 * s,
        label: "全部发放 7 枚".to_owned(),
        active: false,
        action: PanelAction::Command(DebugCommand::GrantAllEmbers),
    });

    // 赌桌、账簿与卢恩快捷操作
    let y1 = 358.0 * s;
    buttons.push(PanelButton {
        x: 12.0 * s,
        y: y1,
        w: col_w,
        h: 26.0 * s,
        label: "立即触发命运赌桌".to_owned(),
        active: false,
        action: PanelAction::Command(DebugCommand::TriggerFateTable),
    });
    buttons.push(PanelButton {
        x: 12.0 * s + col_w + col_gap,
        y: y1,
        w: col_w,
        h: 26.0 * s,
        label: "重置本房帕琪赌桌".to_owned(),
        active: false,
        action: PanelAction::Command(DebugCommand::ResetPatchesFateNode),
    });

    let c3_gap = 6.0 * s;
    let c3_w = ((PANEL_BASE_W - 24.0) * s - c3_gap * 2.0) / 3.0;
    let y2 = 392.0 * s;
    for (col, (label, cmd)) in [
        ("账簿 +5万", DebugCommand::AddEarnedRunes(50_000)),
        ("账簿拉满 18万", DebugCommand::SetEarnedRunes(180_000)),
        ("账簿清零", DebugCommand::SetEarnedRunes(0)),
    ]
    .into_iter()
    .enumerate()
    {
        buttons.push(PanelButton {
            x: 12.0 * s + col as f32 * (c3_w + c3_gap),
            y: y2,
            w: c3_w,
            h: 26.0 * s,
            label: label.to_owned(),
            active: false,
            action: PanelAction::Command(cmd),
        });
    }

    let y3 = 426.0 * s;
    for (col, (label, cmd)) in [
        ("卢恩 +1万", DebugCommand::AddRunes(10_000)),
        ("卢恩清零", DebugCommand::ClearRunes),
        ("重置保底/免死", DebugCommand::ResetPityAndCoin),
    ]
    .into_iter()
    .enumerate()
    {
        buttons.push(PanelButton {
            x: 12.0 * s + col as f32 * (c3_w + c3_gap),
            y: y3,
            w: c3_w,
            h: 26.0 * s,
            label: label.to_owned(),
            active: false,
            action: PanelAction::Command(cmd),
        });
    }

    buttons
}

fn hit_test_button(buttons: &[PanelButton], x: f32, y: f32) -> Option<usize> {
    buttons
        .iter()
        .position(|b| x >= b.x && x <= b.x + b.w && y >= b.y && y <= b.y + b.h)
}

pub(crate) fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let (enabled, debug_vk) = detect_debug_config();
    if !enabled {
        return;
    }
    let _ = thread::Builder::new()
        .name("gambler-debug-panel".into())
        .spawn(move || {
            let _ = catch_unwind(AssertUnwindSafe(|| run_loop(debug_vk)));
        });
}

fn pt(x: f32, y: f32) -> Vector2 {
    Vector2::new(x, y)
}

fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: a.clamp(0.0, 1.0),
    }
}

fn game_window(exclude_hwnd: HWND) -> Option<HWND> {
    struct Search {
        exclude: usize,
        best_area: i64,
        best_hwnd: HWND,
    }
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> BOOL {
        let state = unsafe { &mut *(param.0 as *mut Search) };
        if hwnd.0 as usize == state.exclude {
            return TRUE;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == std::process::id()
            && unsafe { IsWindowVisible(hwnd) }.as_bool()
            && !unsafe { IsIconic(hwnd) }.as_bool()
        {
            let ex = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
            if (ex & (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0)) != 0 {
                return TRUE;
            }
            let mut rect = RECT::default();
            if unsafe { GetClientRect(hwnd, &mut rect) }.is_ok() {
                let area = i64::from(rect.right) * i64::from(rect.bottom);
                if area > state.best_area {
                    state.best_area = area;
                    state.best_hwnd = hwnd;
                }
            }
        }
        TRUE
    }
    const TRUE: BOOL = BOOL(1);
    let mut search = Search {
        exclude: exclude_hwnd.0 as usize,
        best_area: 0,
        best_hwnd: HWND::default(),
    };
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&mut search as *mut _ as isize));
    }
    (search.best_area > 0).then_some(search.best_hwnd)
}

unsafe extern "system" fn panel_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTCLIENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xffff) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xffff) as i16 as f32;
            if let Ok(cache) = layout_cache().try_lock() {
                let buttons = build_buttons(&cache.1, cache.0);
                let hit = hit_test_button(&buttons, x, y).map_or(-1, |i| i as i32);
                HOVER_INDEX.store(hit, Ordering::Relaxed);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xffff) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xffff) as i16 as f32;
            if let Ok(cache) = layout_cache().try_lock() {
                let buttons = build_buttons(&cache.1, cache.0);
                if let Some(idx) = hit_test_button(&buttons, x, y) {
                    match buttons[idx].action {
                        PanelAction::Close => PANEL_OPEN.store(false, Ordering::Release),
                        PanelAction::Command(cmd) => push_command(cmd),
                    }
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

struct PanelRenderer {
    dwrite: IDWriteFactory,
    dc_rt: ID2D1DCRenderTarget,
}

impl PanelRenderer {
    fn new() -> windows::core::Result<Self> {
        let d2d: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: Default::default(),
        };
        let dc_rt = unsafe { d2d.CreateDCRenderTarget(&rt_props)? };
        Ok(Self { dwrite, dc_rt })
    }

    fn make_format(
        &self,
        size: f32,
        weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
        centered: bool,
    ) -> windows::core::Result<IDWriteTextFormat> {
        let fmt = unsafe {
            self.dwrite.CreateTextFormat(
                w!("Microsoft YaHei UI"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size.max(8.0),
                w!("zh-cn"),
            )?
        };
        unsafe {
            fmt.SetTextAlignment(if centered {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            })?;
            fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let sign = self.dwrite.CreateEllipsisTrimmingSign(&fmt)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            fmt.SetTrimming(&trimming, Some(&sign))?;
        }
        Ok(fmt)
    }

    fn layout(
        &self,
        text: &str,
        fmt: &IDWriteTextFormat,
        w: f32,
        h: f32,
    ) -> windows::core::Result<IDWriteTextLayout> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            self.dwrite
                .CreateTextLayout(&wide, fmt, w.max(1.0), h.max(1.0))
        }
    }

    fn brush(&self, color: D2D1_COLOR_F) -> windows::core::Result<ID2D1SolidColorBrush> {
        unsafe { self.dc_rt.CreateSolidColorBrush(&color, None) }
    }

    fn draw_text(&self, layout: &IDWriteTextLayout, x: f32, y: f32, brush: &ID2D1Brush) {
        unsafe {
            self.dc_rt.DrawTextLayout(
                pt(x, y),
                layout,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
    }

    fn render(
        &self,
        hwnd: HWND,
        snap: &DebugPanelSnapshot,
        buttons: &[PanelButton],
        hover: i32,
        dst_x: i32,
        dst_y: i32,
        s: f32,
    ) -> windows::core::Result<()> {
        let bmp_w = (PANEL_BASE_W * s).ceil() as i32;
        let bmp_h = (PANEL_BASE_H * s).ceil() as i32;

        let fmt_title = self.make_format(14.5 * s, DWRITE_FONT_WEIGHT_BOLD, false)?;
        let fmt_body = self.make_format(12.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?;
        let fmt_btn = self.make_format(11.5 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD, true)?;

        let mem_dc: HDC = unsafe { CreateCompatibleDC(None) };
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: bmp_w,
                biHeight: -bmp_h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let hbitmap =
            unsafe { CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)? };
        let old_obj = unsafe { SelectObject(mem_dc, hbitmap.into()) };
        if !bits.is_null() {
            unsafe { write_bytes(bits, 0, (bmp_w * bmp_h * 4) as usize) };
        }

        let draw_res = (|| -> windows::core::Result<()> {
            let bind_rect = RECT {
                left: 0,
                top: 0,
                right: bmp_w,
                bottom: bmp_h,
            };
            unsafe {
                self.dc_rt.BindDC(mem_dc, &bind_rect)?;
                self.dc_rt.BeginDraw();
                self.dc_rt.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));
            }

            let bg_brush = self.brush(rgba(14, 12, 10, 0.92))?;
            let box_brush = self.brush(rgba(26, 22, 18, 0.90))?;
            let border_brush = self.brush(rgba(196, 158, 86, 0.65))?;
            let gold_brush = self.brush(rgba(238, 200, 118, 0.98))?;
            let text_brush = self.brush(rgba(232, 224, 210, 0.96))?;
            let muted_brush = self.brush(rgba(176, 166, 148, 0.88))?;
            let btn_bg = self.brush(rgba(36, 31, 25, 0.95))?;
            let btn_hover = self.brush(rgba(62, 50, 36, 0.98))?;
            let btn_active = self.brush(rgba(48, 76, 48, 0.96))?;
            let btn_active_border = self.brush(rgba(130, 216, 134, 0.90))?;

            let outer = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 1.0,
                    top: 1.0,
                    right: bmp_w as f32 - 1.0,
                    bottom: bmp_h as f32 - 1.0,
                },
                radiusX: 6.0 * s,
                radiusY: 6.0 * s,
            };
            unsafe {
                self.dc_rt.FillRoundedRectangle(&outer, &bg_brush);
                self.dc_rt.DrawRoundedRectangle(&outer, &border_brush, 1.2 * s, None);
            }

            let title = self.layout("赌徒调试伴生台 [工坊 v1.1.7]", &fmt_title, 300.0 * s, 24.0 * s)?;
            self.draw_text(&title, 12.0 * s, 8.0 * s, &gold_brush);

            let info_box = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 12.0 * s,
                    top: 38.0 * s,
                    right: (PANEL_BASE_W - 12.0) * s,
                    bottom: 126.0 * s,
                },
                radiusX: 4.0 * s,
                radiusY: 4.0 * s,
            };
            unsafe {
                self.dc_rt.FillRoundedRectangle(&info_box, &box_brush);
                self.dc_rt.DrawRoundedRectangle(&info_box, &border_brush, 0.8 * s, None);
            }

            let status_line = if !snap.run_active {
                "状态：尚未开始爬塔旅程".to_owned()
            } else if !snap.is_gambler {
                "状态：当前非赌徒职业（仅基础观测）".to_owned()
            } else if snap.in_combat {
                "状态：赌徒 · 战斗中（赌局奖惩已启用）".to_owned()
            } else {
                "状态：赌徒 · 非战斗房间（假人不会扣钱）".to_owned()
            };
            let mult = f32::from(snap.last_mult_bps as u16) / 100.0;
            let info_lines = [
                status_line,
                format!("持有卢恩：{}（筹码 +{}%）", snap.held_runes, snap.chip_pct),
                format!("黄金账簿累计：{}（+{}%）", snap.earned_runes, snap.ledger_pct),
                format!(
                    "上击：{}点 ×{mult:.2} · 保底：{}/10 · 免死：{}",
                    snap.last_face,
                    snap.pity_streak,
                    if snap.coin_used { "已用" } else { "就绪" }
                ),
                format!(
                    "帕琪第3按钮钩子：{} · 本节点赌桌：{}",
                    if snap.patches_hook_ok { "正常" } else { "未挂载" },
                    if snap.patches_used { "已用" } else { "可用" }
                ),
            ];
            for (i, line) in info_lines.iter().enumerate() {
                let ly = self.layout(line, &fmt_body, (PANEL_BASE_W - 36.0) * s, 16.0 * s)?;
                self.draw_text(&ly, 18.0 * s, (42.0 + i as f32 * 16.5) * s, &text_brush);
            }

            for (label, y) in [
                ("锁定命运骰子点数（战斗命中直接生效）", 132.0 * s),
                ("赌徒专属余烬（点击立即发放）", 184.0 * s),
                ("命运赌桌 / 账簿 / 卢恩快捷调试", 336.0 * s),
            ] {
                let ly = self.layout(label, &fmt_body, (PANEL_BASE_W - 24.0) * s, 18.0 * s)?;
                self.draw_text(&ly, 12.0 * s, y, &gold_brush);
            }

            for (idx, btn) in buttons.iter().enumerate() {
                let is_hover = hover == idx as i32;
                let fill: &ID2D1Brush = if btn.active {
                    &btn_active
                } else if is_hover {
                    &btn_hover
                } else {
                    &btn_bg
                };
                let stroke: &ID2D1Brush = if btn.active {
                    &btn_active_border
                } else {
                    &border_brush
                };
                let rect = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: btn.x,
                        top: btn.y,
                        right: btn.x + btn.w,
                        bottom: btn.y + btn.h,
                    },
                    radiusX: 4.0 * s,
                    radiusY: 4.0 * s,
                };
                unsafe {
                    self.dc_rt.FillRoundedRectangle(&rect, fill);
                    self.dc_rt.DrawRoundedRectangle(&rect, stroke, 0.9 * s, None);
                }
                let ly = self.layout(&btn.label, &fmt_btn, btn.w - 4.0 * s, btn.h)?;
                self.draw_text(&ly, btn.x + 2.0 * s, btn.y, &text_brush);
            }

            let footer = self.layout(
                "热键：与爬塔调试同键开关，或 Ctrl+F9 独立开关（点击不抢焦点）",
                &fmt_body,
                (PANEL_BASE_W - 24.0) * s,
                22.0 * s,
            )?;
            self.draw_text(&footer, 12.0 * s, 466.0 * s, &muted_brush);

            unsafe { self.dc_rt.EndDraw(None, None) }
        })();

        if draw_res.is_ok() {
            let dst_pt = POINT { x: dst_x, y: dst_y };
            let src_pt = POINT { x: 0, y: 0 };
            let win_size = SIZE {
                cx: bmp_w,
                cy: bmp_h,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            unsafe {
                let _ = UpdateLayeredWindow(
                    hwnd,
                    None,
                    Some(&dst_pt),
                    Some(&win_size),
                    Some(mem_dc),
                    Some(&src_pt),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }

        unsafe {
            SelectObject(mem_dc, old_obj);
            let _ = DeleteObject(hbitmap.into());
            let _ = DeleteDC(mem_dc);
        }
        draw_res
    }
}

fn run_loop(debug_vk: u16) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let renderer = match PanelRenderer::new() {
        Ok(r) => r,
        Err(e) => {
            crate::emit_log(format!("debug_panel_init_err={e:?}"));
            unsafe { CoUninitialize() };
            return;
        }
    };

    let hinstance = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
    let class_name = w!("ErdtreeGamblerDebugPanel");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(panel_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe { RegisterClassW(&wc) };

    let Ok(panel_hwnd) = (unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("Erdtree Gambler Debug Panel"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
    }) else {
        unsafe { CoUninitialize() };
        return;
    };

    let mut game_hwnd = HWND::default();
    let mut shown = false;
    let mut prev_debug_down = false;
    let mut prev_f9_down = false;
    let mut last_snap: Option<DebugPanelSnapshot> = None;
    let mut last_hover: i32 = -2;
    let mut last_geom: Option<(i32, i32, u32)> = None;

    loop {
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, Some(panel_hwnd), 0, 0, PM_REMOVE) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        if game_hwnd.0.is_null() || !unsafe { IsWindow(Some(game_hwnd)) }.as_bool() {
            game_hwnd = game_window(panel_hwnd).unwrap_or_default();
        }

        let fg = unsafe { GetForegroundWindow() };
        let mut fg_pid = 0u32;
        if !fg.0.is_null() {
            unsafe { GetWindowThreadProcessId(fg, Some(&mut fg_pid)) };
        }
        let is_fg = fg == game_hwnd || fg == panel_hwnd || fg_pid == std::process::id();

        if is_fg {
            let debug_down = unsafe { GetAsyncKeyState(i32::from(debug_vk)) } < 0;
            if debug_down && !prev_debug_down {
                let next = !PANEL_OPEN.load(Ordering::Acquire);
                PANEL_OPEN.store(next, Ordering::Release);
            }
            prev_debug_down = debug_down;

            let ctrl_down = unsafe { GetAsyncKeyState(VK_CONTROL) } < 0;
            let f9_down = unsafe { GetAsyncKeyState(VK_F9) } < 0;
            if ctrl_down && f9_down && !prev_f9_down {
                let next = !PANEL_OPEN.load(Ordering::Acquire);
                PANEL_OPEN.store(next, Ordering::Release);
            }
            prev_f9_down = f9_down;
        } else {
            prev_debug_down = false;
            prev_f9_down = false;
        }

        let open = PANEL_OPEN.load(Ordering::Acquire);
        let mut client_rect = RECT::default();
        let can_show = open
            && !game_hwnd.0.is_null()
            && is_fg
            && !unsafe { IsIconic(game_hwnd) }.as_bool()
            && unsafe { GetClientRect(game_hwnd, &mut client_rect) }.is_ok()
            && client_rect.right > 400
            && client_rect.bottom > 400;

        if !can_show {
            if shown {
                unsafe {
                    let _ = ShowWindow(panel_hwnd, SW_HIDE);
                }
                shown = false;
            }
            thread::sleep(Duration::from_millis(50));
            continue;
        }

        let s = (client_rect.bottom as f32 / 1080.0).clamp(0.70, 1.6);
        let mut origin = POINT { x: 0, y: 0 };
        unsafe {
            let _ = ClientToScreen(game_hwnd, &mut origin);
        }
        let dst_x = origin.x + (client_rect.right as f32 * 0.16).round() as i32;
        let dst_y = origin.y + (client_rect.bottom as f32 * 0.06).round() as i32;
        let geom = (dst_x, dst_y, s.to_bits());

        let snap = snap_slot()
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let hover = HOVER_INDEX.load(Ordering::Relaxed);

        if !shown
            || last_snap.as_ref() != Some(&snap)
            || last_hover != hover
            || last_geom != Some(geom)
        {
            if let Ok(mut cache) = layout_cache().lock() {
                *cache = (s, snap.clone());
            }
            let buttons = build_buttons(&snap, s);
            if renderer
                .render(panel_hwnd, &snap, &buttons, hover, dst_x, dst_y, s)
                .is_ok()
            {
                if !shown {
                    unsafe {
                        let _ = ShowWindow(panel_hwnd, SW_SHOWNOACTIVATE);
                    }
                    shown = true;
                }
                last_snap = Some(snap);
                last_hover = hover;
                last_geom = Some(geom);
            }
        }

        thread::sleep(Duration::from_millis(45));
    }

    #[allow(unreachable_code)]
    unsafe {
        let _ = DestroyWindow(panel_hwnd);
        CoUninitialize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_debug_mode_and_hotkey_from_tower_options_ini() {
        assert_eq!(parse_debug_ini("# comment\ndebug=1\nkey.debug=F8\n"), (true, 0x77));
        assert_eq!(parse_debug_ini("debug=false\nkey.debug=Delete\n"), (false, 0x2E));
        assert_eq!(parse_debug_ini("debug = TRUE\n"), (true, 0x2E));
        assert_eq!(parse_debug_ini(""), (false, 0x2E));
    }

    #[test]
    fn button_layout_has_no_overlap_and_hits_cleanly() {
        let snap = DebugPanelSnapshot {
            run_active: true,
            is_gambler: true,
            forced_face: 6,
            ember_flags: crate::BIT_DOUBLE_COIN,
            ..Default::default()
        };
        let buttons = build_buttons(&snap, 1.0);
        assert_eq!(buttons.len(), 24);
        for (i, a) in buttons.iter().enumerate() {
            assert!(a.x >= 0.0 && a.y >= 0.0);
            assert!(a.x + a.w <= PANEL_BASE_W);
            assert!(a.y + a.h <= PANEL_BASE_H);
            let cx = a.x + a.w * 0.5;
            let cy = a.y + a.h * 0.5;
            assert_eq!(hit_test_button(&buttons, cx, cy), Some(i));
            for (j, b) in buttons.iter().enumerate().skip(i + 1) {
                let overlap =
                    a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y;
                assert!(!overlap, "buttons {i} and {j} overlap");
            }
        }
    }
}
