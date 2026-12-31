#![allow(unsafe_code)]

//! 原生 Win32 分层浮层的 unsafe 封装：独立窗口线程、置顶/不激活/点击穿透样式、GDI 双行文本绘制、定时置顶与自动隐藏。
//!
//! 线程模型：一条专用线程注册窗口类并创建隐藏的 `WS_POPUP` 分层窗口，随后进入 `GetMessageW` 消息循环；
//! 其它线程通过 `post_show` 投递 `WM_APP_OVERLAY_SHOW` 线程消息唤醒显示，通过 `post_quit` 投递 `WM_QUIT` 退出。
//! 窗口与 GDI 状态全部保存在本线程 `thread_local`，不跨线程共享任何 HWND/HDC/字体句柄。

use std::cell::RefCell;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateRoundRectRgn, CreateSolidBrush, DeleteObject,
    DrawTextW, Ellipse, EndPaint, GetDC, GetMonitorInfoW, GetTextExtentPoint32W, InvalidateRect,
    MonitorFromWindow, ReleaseDC, RoundRect, SelectObject, SetBkMode, SetTextColor, SetWindowRgn,
    UpdateWindow, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_SEMIBOLD,
    HBRUSH, HDC, HFONT, HGDIOBJ, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    GetMessageW, GetSystemMetrics, KillTimer, RegisterClassExW, SetLayeredWindowAttributes,
    SetTimer, SetWindowPos, ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW, HICON,
    HWND_TOPMOST, LWA_ALPHA, MSG, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE, WM_APP,
    WM_ERASEBKGND, WM_PAINT, WM_QUIT, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::overlay_toast::{
    bottom_right_position, layout_for_text_widths, OverlayLayout, ToastPayload, OVERLAY_DURATION_MS,
};

/// 浮层窗口类名（进程内唯一，专用线程注册）。
const WINDOW_CLASS_NAME: PCWSTR = w!("MacroBridgeOverlayToastWindow");
/// 显示线程消息：主线程写入待显示内容后投递，唤醒浮层线程刷新并显示。
const WM_APP_OVERLAY_SHOW: u32 = WM_APP + 0x20;
/// 浮层定时器 id（重新声明置顶 + 到期隐藏共用）。
const OVERLAY_TIMER_ID: usize = 1;
/// 定时器间隔：显示期间每 150ms 重新置顶一次，兼顾及时性与低开销。
const OVERLAY_TIMER_INTERVAL_MS: u32 = 150;
/// 整窗透明度（0..=255）：微透明以贴近现有深色提示风格。
const OVERLAY_ALPHA: u8 = 242;

// 配色（COLORREF = 0x00BBGGRR）。
const COLOR_BG: COLORREF = COLORREF(0x0022_1C18); // #181C22 深灰蓝底
const COLOR_BORDER: COLORREF = COLORREF(0x004C_732E); // 深色背景上 45% #4ADE80 混合出的边框绿
const COLOR_DOT: COLORREF = COLORREF(0x0080_DE4A); // #4ADE80 强调绿
const COLOR_TITLE: COLORREF = COLORREF(0x00BC_B0A8); // #A8B0BC 次要标题灰
const COLOR_BODY: COLORREF = COLORREF(0x00F6_F4F3); // #F3F4F6 正文近白

const FONT_FACE: PCWSTR = w!("Microsoft YaHei UI");

thread_local! {
    /// 仅浮层线程访问的窗口状态（其余线程只通过 `pending` 槽传文本）。
    static OVERLAY_CONTEXT: RefCell<Option<OverlayContext>> = const { RefCell::new(None) };
}

struct OverlayContext {
    pending: Arc<Mutex<Option<ToastPayload>>>,
    layout: Option<OverlayLayout>,
    title_utf16: Vec<u16>,
    body_utf16: Vec<u16>,
    visible_until: Option<Instant>,
}

/// 浮层线程入口：创建隐藏分层窗口 → 通知就绪 → 运行消息循环，直到收到 `WM_QUIT`。
pub(crate) fn run_message_loop(
    pending: Arc<Mutex<Option<ToastPayload>>>,
    ready_tx: mpsc::SyncSender<Result<u32, String>>,
) {
    super::msg::force_create_message_queue();
    let hwnd = match create_overlay_window() {
        Ok(hwnd) => hwnd,
        Err(message) => {
            let _ = ready_tx.send(Err(message));
            return;
        }
    };
    OVERLAY_CONTEXT.with(|slot| {
        *slot.borrow_mut() = Some(OverlayContext {
            pending,
            layout: None,
            title_utf16: Vec::new(),
            body_utf16: Vec::new(),
            visible_until: None,
        });
    });
    let thread_id = super::msg::current_thread_id();
    if ready_tx.send(Ok(thread_id)).is_err() {
        destroy_overlay_window(hwnd);
        return;
    }

    loop {
        let mut msg = MSG::default();
        // SAFETY: &mut msg 指向栈上有效 MSG；GetMessageW 阻塞读取本线程消息队列（hwnd=None 同时接收线程消息），
        // 返回 0 表示 WM_QUIT、-1 表示错误，两者都结束消息循环。
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        if msg.hwnd.0.is_null() {
            // 线程消息（PostThreadMessage 投递）：仅处理自定义显示唤醒，其余忽略。
            if msg.message == WM_APP_OVERLAY_SHOW {
                show_pending(hwnd);
            }
            continue;
        }
        // SAFETY: msg 来自本线程 GetMessageW 成功返回的完整 MSG，同步传给 TranslateMessage/DispatchMessageW 合法。
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    OVERLAY_CONTEXT.with(|slot| {
        let _ = slot.borrow_mut().take();
    });
    destroy_overlay_window(hwnd);
}

/// 由任意线程调用（经 `ToastOverlay::show`）：投递显示线程消息，异步不阻塞。
pub(crate) fn post_show(thread_id: u32) -> bool {
    super::msg::post_thread_message(thread_id, WM_APP_OVERLAY_SHOW, 0, 0)
}

/// 由任意线程调用（`ToastOverlay` 释放时）：投递 WM_QUIT 让浮层线程退出并销毁窗口。
pub(crate) fn post_quit(thread_id: u32) -> bool {
    super::msg::post_thread_message(thread_id, WM_QUIT, 0, 0)
}

/// 测试专用：读取浮层窗口的扩展样式与可见状态，用于断言置顶/不激活/点击穿透样式与自动隐藏。
#[cfg(test)]
pub(crate) fn overlay_window_style_for_test() -> Option<(u32, bool)> {
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetWindowLongPtrW, IsWindowVisible, GWL_EXSTYLE,
    };
    // SAFETY: FindWindowW 仅按已注册类名查找窗口；GetWindowLongPtrW/IsWindowVisible 为只读查询，无外部指针参数。
    unsafe {
        let hwnd = FindWindowW(WINDOW_CLASS_NAME, PCWSTR::null()).ok()?;
        if hwnd.0.is_null() {
            return None;
        }
        Some((
            GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
            IsWindowVisible(hwnd).as_bool(),
        ))
    }
}

fn create_overlay_window() -> Result<HWND, String> {
    // SAFETY: GetModuleHandleW(None) 仅查询当前进程主模块句柄，不接收外部指针。
    let module =
        unsafe { GetModuleHandleW(None) }.map_err(|e| format!("获取当前模块句柄失败：{e}"))?;
    if module.0.is_null() {
        return Err("获取当前模块句柄失败：句柄为空".to_string());
    }
    let hinstance = HINSTANCE(module.0);

    let window_class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(toast_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: HICON(std::ptr::null_mut()),
        hCursor: windows::Win32::UI::WindowsAndMessaging::HCURSOR(std::ptr::null_mut()),
        hbrBackground: HBRUSH(std::ptr::null_mut()),
        lpszMenuName: PCWSTR(std::ptr::null()),
        lpszClassName: WINDOW_CLASS_NAME,
        hIconSm: HICON(std::ptr::null_mut()),
    };
    // SAFETY: window_class 为栈上完整初始化且 cbSize 正确的 WNDCLASSEXW，类名指向静态宽字符串。
    let atom = unsafe { RegisterClassExW(&window_class) };
    if atom == 0 {
        // SAFETY: 紧跟失败的 RegisterClassExW 读取本线程 LastError；类已存在（1410）可复用，不算失败。
        let last_error = unsafe { GetLastError() }.0;
        if last_error != 1410 {
            return Err(format!(
                "注册方案切换提示浮层窗口类失败（Win32 错误码 {last_error}）"
            ));
        }
    }

    let ex_style =
        WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
    // SAFETY: 窗口类已注册；类名/标题为静态宽字符串；无父窗口与菜单；lpparam=None；hInstance 为本模块有效句柄。
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            WINDOW_CLASS_NAME,
            w!("MacroBridge Overlay Toast"),
            WS_POPUP,
            0,
            0,
            100,
            50,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .map_err(|e| format!("创建方案切换提示浮层窗口失败：{e}"))?;

    // SAFETY: hwnd 为刚创建的有效分层窗口句柄；仅设置整窗 alpha（LWA_ALPHA），无指针参数。
    if let Err(e) =
        unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), OVERLAY_ALPHA, LWA_ALPHA) }
    {
        destroy_overlay_window(hwnd);
        return Err(format!("设置方案切换提示浮层透明度失败：{e}"));
    }
    Ok(hwnd)
}

fn destroy_overlay_window(hwnd: HWND) {
    // SAFETY: hwnd 为本线程创建的有效窗口句柄；KillTimer/DestroyWindow 只作用于该窗口，重复调用安全。
    unsafe {
        let _ = KillTimer(Some(hwnd), OVERLAY_TIMER_ID);
        let _ = DestroyWindow(hwnd);
    }
}

unsafe extern "system" fn toast_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            paint_toast(hwnd);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == OVERLAY_TIMER_ID {
                handle_overlay_timer(hwnd);
                return LRESULT(0);
            }
            // SAFETY: 非浮层定时器消息原样交给默认窗口过程处理。
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        // SAFETY: 其余消息（含 WM_NCCREATE/WM_CREATE/WM_DESTROY 等）交给默认窗口过程处理，不访问应用状态。
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// 取出最近一次由 `show` 写入的文本（后写覆盖先写），没有则忽略本次唤醒。
fn take_pending() -> Option<ToastPayload> {
    OVERLAY_CONTEXT.with(|slot| {
        let pending = slot.borrow().as_ref().map(|ctx| Arc::clone(&ctx.pending))?;
        let mut guard = pending.lock().ok()?;
        guard.take()
    })
}

fn show_pending(hwnd: HWND) {
    let Some(payload) = take_pending() else {
        return;
    };

    let monitor = target_monitor(hwnd);
    let dpi = monitor_dpi(monitor);
    let work_area = monitor_work_area(monitor);
    let (title_width_px, body_width_px) = measure_payload(dpi, &payload);
    let layout = layout_for_text_widths(dpi, title_width_px, body_width_px);
    let (x, y) = bottom_right_position(work_area, layout.width, layout.height, layout.margin);
    let title_utf16: Vec<u16> = payload.title.encode_utf16().collect();
    let body_utf16: Vec<u16> = payload.body.encode_utf16().collect();
    let visible_until = Instant::now() + Duration::from_millis(u64::from(OVERLAY_DURATION_MS));

    OVERLAY_CONTEXT.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.layout = Some(layout);
            ctx.title_utf16 = title_utf16;
            ctx.body_utf16 = body_utf16;
            ctx.visible_until = Some(visible_until);
        }
    });

    apply_round_region(hwnd, &layout);
    // SAFETY: hwnd 为有效浮层窗口句柄；坐标尺寸为已计算的物理像素；SWP_NOACTIVATE 不抢前台焦点；
    // HWND_TOPMOST 置顶，SWP_SHOWWINDOW 显示；InvalidateRect/UpdateWindow/SetTimer 均作用于该窗口。
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            layout.width,
            layout.height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = InvalidateRect(Some(hwnd), None, false);
        let _ = UpdateWindow(hwnd);
        // 同一 id 重复调用会重置定时器，连按切换时停留时长随之重新计时。
        SetTimer(
            Some(hwnd),
            OVERLAY_TIMER_ID,
            OVERLAY_TIMER_INTERVAL_MS,
            None,
        );
    }
}

/// 用圆角区域裁剪窗口（Win10/11 下与 DWM 圆角等效且不依赖 DWM 模块）。
fn apply_round_region(hwnd: HWND, layout: &OverlayLayout) {
    // SAFETY: 仅按整数尺寸创建圆角区域，无指针参数；区域创建失败返回空句柄，下面判空后跳过。
    let region = unsafe {
        CreateRoundRectRgn(
            0,
            0,
            layout.width + 1,
            layout.height + 1,
            layout.radius * 2,
            layout.radius * 2,
        )
    };
    if region.0.is_null() {
        return;
    }
    // SAFETY: region 为刚创建的有效 HRGN；SetWindowRgn 成功时系统接管区域所有权（不得再删除），
    // 失败时所有权仍归调用方，需要 DeleteObject 释放。
    unsafe {
        let applied = SetWindowRgn(hwnd, Some(region), true) != 0;
        if !applied {
            let _ = DeleteObject(HGDIOBJ(region.0));
        }
    }
}

fn handle_overlay_timer(hwnd: HWND) {
    let expired = OVERLAY_CONTEXT.with(|slot| {
        let mut guard = slot.borrow_mut();
        match guard.as_mut() {
            Some(ctx) => match ctx.visible_until {
                Some(deadline) if Instant::now() < deadline => false,
                _ => {
                    ctx.visible_until = None;
                    true
                }
            },
            None => true,
        }
    });

    if expired {
        // SAFETY: hwnd 为有效浮层窗口；KillTimer 停止重绘定时器，SW_HIDE 隐藏窗口（不激活/不改变焦点）。
        unsafe {
            let _ = KillTimer(Some(hwnd), OVERLAY_TIMER_ID);
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        return;
    }

    // 显示期间周期性重新声明置顶：全屏游戏或其他置顶窗口在浮层显示期间抢到前台时，
    // HWND_TOPMOST 会把浮层重新放到置顶窗口带最上层；SWP_NOACTIVATE 保证不抢焦点。
    // SAFETY: hwnd 为有效浮层窗口；SWP_NOMOVE|SWP_NOSIZE 保持位置与尺寸不变。
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        );
    }
}

/// 目标显示器：优先取当前前台窗口（全屏游戏）所在显示器，取不到时回退到浮层窗口所在显示器。
fn target_monitor(hwnd: HWND) -> HMONITOR {
    // SAFETY: GetForegroundWindow 无参数只读查询；返回空句柄表示当前无前台窗口。
    let foreground = unsafe { GetForegroundWindow() };
    let monitor = if foreground.0.is_null() {
        HMONITOR(std::ptr::null_mut())
    } else {
        // SAFETY: foreground 为有效前台窗口句柄；MONITOR_DEFAULTTONEAREST 在窗口跨屏/坐标异常时返回最近显示器。
        unsafe { MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST) }
    };
    if !monitor.0.is_null() {
        return monitor;
    }
    // SAFETY: hwnd 为有效浮层窗口句柄，同上返回最近显示器。
    unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }
}

fn monitor_dpi(monitor: HMONITOR) -> u32 {
    if monitor.0.is_null() {
        return 96;
    }
    let mut dpi_x = 0_u32;
    let mut dpi_y = 0_u32;
    // SAFETY: monitor 为有效显示器句柄；dpi_x/dpi_y 为栈上可写 u32，GetDpiForMonitor 仅写入这两个输出参数。
    let result = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    if result.is_ok() && (72..=480).contains(&dpi_x) {
        dpi_x
    } else {
        96
    }
}

fn monitor_work_area(monitor: HMONITOR) -> (i32, i32, i32, i32) {
    if !monitor.0.is_null() {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            rcMonitor: RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            rcWork: RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            dwFlags: 0,
        };
        // SAFETY: monitor 为有效显示器句柄；info 为栈上已初始化 cbSize 的 MONITORINFO 输出结构。
        let ok = unsafe { GetMonitorInfoW(monitor, &mut info) };
        if ok.as_bool() {
            return (
                info.rcWork.left,
                info.rcWork.top,
                info.rcWork.right,
                info.rcWork.bottom,
            );
        }
    }
    // SAFETY: GetSystemMetrics 为无指针只读查询，失败时返回 0，下面用 max(1) 兜底避免除零/零尺寸窗口。
    let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    (0, 0, width.max(1), height.max(1))
}

fn measure_payload(dpi: u32, payload: &ToastPayload) -> (i32, i32) {
    let metrics = layout_for_text_widths(dpi, 0, 0);
    // SAFETY: GetDC(None) 返回屏幕设备上下文用于量测文本，用完必须 ReleaseDC 配对释放。
    let hdc = unsafe { GetDC(None) };
    if hdc.0.is_null() {
        return (0, 0);
    }
    let title_font = create_font(metrics.title_font_height, FW_SEMIBOLD);
    let body_font = create_font(metrics.body_font_height, FW_SEMIBOLD);
    let title_width = measure_text_px(hdc, title_font, &payload.title);
    let body_width = measure_text_px(hdc, body_font, &payload.body);
    if let Some(font) = title_font {
        // SAFETY: font 为本函数创建、已从 DC 取消选择的 HFONT，可安全删除。
        unsafe {
            let _ = DeleteObject(HGDIOBJ(font.0));
        }
    }
    if let Some(font) = body_font {
        // SAFETY: 同上。
        unsafe {
            let _ = DeleteObject(HGDIOBJ(font.0));
        }
    }
    // SAFETY: hdc 为上面 GetDC 取得的有效 DC，配对释放。
    unsafe {
        let _ = ReleaseDC(None, hdc);
    }
    (title_width, body_width)
}

fn create_font(
    pixel_height: i32,
    weight: windows::Win32::Graphics::Gdi::FONT_WEIGHT,
) -> Option<HFONT> {
    // SAFETY: 参数均为纯整数/枚举/静态字体名宽字符串，无指针生命周期问题；负高度表示字符高度（像素）。
    let font = unsafe {
        CreateFontW(
            -pixel_height.max(8),
            0,
            0,
            0,
            weight.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            FONT_FACE,
        )
    };
    if font.0.is_null() {
        None
    } else {
        Some(font)
    }
}

fn measure_text_px(hdc: HDC, font: Option<HFONT>, text: &str) -> i32 {
    let Some(font) = font else {
        return 0;
    };
    let utf16: Vec<u16> = text.encode_utf16().collect();
    if utf16.is_empty() {
        return 0;
    }
    let mut size = SIZE { cx: 0, cy: 0 };
    // SAFETY: hdc 为有效 DC；font 为有效字体句柄；utf16/size 为栈上有效切片与输出结构，调用后恢复原选中字体。
    unsafe {
        let previous = SelectObject(hdc, HGDIOBJ(font.0));
        let ok = GetTextExtentPoint32W(hdc, &utf16, &mut size);
        let _ = SelectObject(hdc, previous);
        if ok.as_bool() {
            size.cx.max(0)
        } else {
            0
        }
    }
}

fn paint_toast(hwnd: HWND) {
    let snapshot = OVERLAY_CONTEXT.with(|slot| {
        slot.borrow().as_ref().and_then(|ctx| {
            ctx.layout
                .map(|layout| (layout, ctx.title_utf16.clone(), ctx.body_utf16.clone()))
        })
    });
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: hwnd 为有效窗口句柄；ps 为栈上有效 PAINTSTRUCT，BeginPaint 成功后必须配对 EndPaint。
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    if hdc.0.is_null() {
        return;
    }
    if let Some((layout, title, body)) = snapshot {
        draw_overlay(hdc, &layout, &title, &body);
    }
    // SAFETY: hdc/ps 来自本函数 BeginPaint，配对结束绘制。
    unsafe {
        let _ = EndPaint(hwnd, &ps);
    }
}

fn draw_overlay(hdc: HDC, layout: &OverlayLayout, title: &[u16], body: &[u16]) {
    // SAFETY: hdc 为 BeginPaint 返回的有效设备上下文；所有 GDI 对象（画刷/画笔/字体）都在本函数内创建并在恢复
    // 原选中对象后 DeleteObject 释放；title/body 为有效 UTF-16 切片（仅绘制期间只读），RECT 为栈上有效结构。
    unsafe {
        let bg_brush = CreateSolidBrush(COLOR_BG);
        let border_pen = CreatePen(PS_SOLID, 1, COLOR_BORDER);
        let previous_brush = SelectObject(hdc, HGDIOBJ(bg_brush.0));
        let previous_pen = SelectObject(hdc, HGDIOBJ(border_pen.0));
        let _ = RoundRect(
            hdc,
            0,
            0,
            layout.width,
            layout.height,
            layout.radius * 2,
            layout.radius * 2,
        );

        // 左侧绿色圆点（与现有网页提示风格一致）。
        let dot_brush = CreateSolidBrush(COLOR_DOT);
        let dot_pen = CreatePen(PS_SOLID, 1, COLOR_DOT);
        let dot_previous_brush = SelectObject(hdc, HGDIOBJ(dot_brush.0));
        let dot_previous_pen = SelectObject(hdc, HGDIOBJ(dot_pen.0));
        let _ = Ellipse(
            hdc,
            layout.dot_left,
            layout.dot_top,
            layout.dot_left + layout.dot_size,
            layout.dot_top + layout.dot_size,
        );
        let _ = SelectObject(hdc, dot_previous_brush);
        let _ = SelectObject(hdc, dot_previous_pen);
        let _ = DeleteObject(HGDIOBJ(dot_brush.0));
        let _ = DeleteObject(HGDIOBJ(dot_pen.0));

        let _ = SetBkMode(hdc, TRANSPARENT);

        if let Some(font) = create_font(layout.title_font_height, FW_SEMIBOLD) {
            if !title.is_empty() {
                let previous_font = SelectObject(hdc, HGDIOBJ(font.0));
                let _ = SetTextColor(hdc, COLOR_TITLE);
                let mut text_rect = RECT {
                    left: layout.text_left,
                    top: layout.title_top,
                    right: layout.text_left + layout.text_width,
                    bottom: layout.title_top + layout.title_height,
                };
                let mut buffer = title.to_vec();
                let _ = DrawTextW(
                    hdc,
                    &mut buffer,
                    &mut text_rect,
                    DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
                let _ = SelectObject(hdc, previous_font);
            }
            let _ = DeleteObject(HGDIOBJ(font.0));
        }

        if let Some(font) = create_font(layout.body_font_height, FW_SEMIBOLD) {
            if !body.is_empty() {
                let previous_font = SelectObject(hdc, HGDIOBJ(font.0));
                let _ = SetTextColor(hdc, COLOR_BODY);
                let mut text_rect = RECT {
                    left: layout.text_left,
                    top: layout.body_top,
                    right: layout.text_left + layout.text_width,
                    bottom: layout.body_top + layout.body_height,
                };
                let mut buffer = body.to_vec();
                let _ = DrawTextW(
                    hdc,
                    &mut buffer,
                    &mut text_rect,
                    DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
                let _ = SelectObject(hdc, previous_font);
            }
            let _ = DeleteObject(HGDIOBJ(font.0));
        }

        // 恢复原始选中对象后再删除本函数创建的背景画刷/边框画笔。
        let _ = SelectObject(hdc, previous_brush);
        let _ = SelectObject(hdc, previous_pen);
        let _ = DeleteObject(HGDIOBJ(bg_brush.0));
        let _ = DeleteObject(HGDIOBJ(border_pen.0));
    }
}
