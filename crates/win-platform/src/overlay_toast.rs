//! 方案切换置顶浮层提示（应用处于后台/全屏游戏前台时，在右下角显示 2.5 秒「已切换方案」）。
//!
//! 设计要点：
//! - 使用**原生 Win32 分层窗口**而非 WebView 提示窗：创建/显示零 WebView 初始化延迟，且不依赖主窗口是否可见；
//! - 窗口样式 `WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT`：
//!   置顶、不抢焦点、不在任务栏/Alt+Tab 出现、鼠标点击穿透（不会误触全屏游戏内点击）；
//! - 独立消息线程承载窗口，显示期间每 150ms 重新声明 `HWND_TOPMOST`，最大化压过全屏游戏窗口的层级；
//! - 定位到**前台窗口所在显示器**的工作区右下角（多显示器 + 每显示器 DPI 缩放正确）。
//!
//! 本模块无 unsafe；所有 Win32 调用隔离在 `win32/overlay_toast.rs`。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use core_types::ApiError;

/// 浮层停留时长（毫秒）：2.5 秒（满足「2~3 秒」可读时长）。
pub const OVERLAY_DURATION_MS: u32 = 2_500;

/// 方案切换浮层的标题行文案。
pub const PROFILE_SWITCH_TITLE: &str = "已切换方案";

/// 等待浮层线程就绪的超时（初始化仅注册窗口类 + 创建隐藏窗口，正常 < 100ms）。
const OVERLAY_READY_TIMEOUT: Duration = Duration::from_secs(3);

/// 一次浮层显示的内容（标题行 + 主文案行）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToastPayload {
    pub title: String,
    pub body: String,
}

/// 96 DPI 下的逻辑布局常量；实际像素按显示器 DPI 等比缩放。
const BASE_DPI: i64 = 96;
const LOGICAL_HEIGHT: i32 = 68;
const LOGICAL_RADIUS: i32 = 10;
const LOGICAL_MARGIN: i32 = 24;
const LOGICAL_DOT_SIZE: i32 = 10;
const LOGICAL_DOT_LEFT: i32 = 18;
const LOGICAL_DOT_TOP: i32 = (LOGICAL_HEIGHT - LOGICAL_DOT_SIZE) / 2;
const LOGICAL_TEXT_LEFT: i32 = LOGICAL_DOT_LEFT + LOGICAL_DOT_SIZE + 12;
const LOGICAL_PAD_RIGHT: i32 = 22;
const LOGICAL_MIN_WIDTH: i32 = 236;
const LOGICAL_MAX_WIDTH: i32 = 470;
const LOGICAL_MAX_TEXT_WIDTH: i32 = LOGICAL_MAX_WIDTH - LOGICAL_TEXT_LEFT - LOGICAL_PAD_RIGHT;
const LOGICAL_TITLE_TOP: i32 = 10;
const LOGICAL_TITLE_HEIGHT: i32 = 20;
const LOGICAL_TITLE_FONT: i32 = 15;
const LOGICAL_BODY_TOP: i32 = 30;
const LOGICAL_BODY_HEIGHT: i32 = 29;
const LOGICAL_BODY_FONT: i32 = 21;

/// 浮层像素布局（全部为物理像素，已按 DPI 缩放）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayLayout {
    pub width: i32,
    pub height: i32,
    pub radius: i32,
    pub margin: i32,
    pub dot_left: i32,
    pub dot_top: i32,
    pub dot_size: i32,
    pub text_left: i32,
    /// 标题/正文可用文本宽度（已扣除圆点与左右内边距）。
    pub text_width: i32,
    pub title_top: i32,
    pub title_height: i32,
    pub body_top: i32,
    pub body_height: i32,
    pub title_font_height: i32,
    pub body_font_height: i32,
}

/// 把 96 DPI 逻辑像素换算为指定 DPI 下的物理像素（四舍五入，DPI 限制在 72..=480 防极端值）。
pub fn scale_logical(logical: i32, dpi: u32) -> i32 {
    let dpi = i64::from(dpi.clamp(72, 480));
    let scaled = (i64::from(logical) * dpi + BASE_DPI / 2) / BASE_DPI;
    i32::try_from(scaled).unwrap_or(i32::MAX)
}

/// 根据标题/正文实测像素宽度计算浮层布局：宽度在 `[MIN_WIDTH, MAX_WIDTH]` 间自适应。
pub fn layout_for_text_widths(dpi: u32, title_width_px: i32, body_width_px: i32) -> OverlayLayout {
    let max_text_width = scale_logical(LOGICAL_MAX_TEXT_WIDTH, dpi).max(1);
    let min_width = scale_logical(LOGICAL_MIN_WIDTH, dpi);
    let max_width = scale_logical(LOGICAL_MAX_WIDTH, dpi);
    let text_left = scale_logical(LOGICAL_TEXT_LEFT, dpi);
    let pad_right = scale_logical(LOGICAL_PAD_RIGHT, dpi);
    let needed_text = title_width_px.max(body_width_px).max(0).min(max_text_width);
    let width = (text_left + needed_text + pad_right)
        .max(min_width)
        .min(max_width);
    let text_width = (width - text_left - pad_right).max(0);
    OverlayLayout {
        width,
        height: scale_logical(LOGICAL_HEIGHT, dpi),
        radius: scale_logical(LOGICAL_RADIUS, dpi),
        margin: scale_logical(LOGICAL_MARGIN, dpi),
        dot_left: scale_logical(LOGICAL_DOT_LEFT, dpi),
        dot_top: scale_logical(LOGICAL_DOT_TOP, dpi),
        dot_size: scale_logical(LOGICAL_DOT_SIZE, dpi),
        text_left,
        text_width,
        title_top: scale_logical(LOGICAL_TITLE_TOP, dpi),
        title_height: scale_logical(LOGICAL_TITLE_HEIGHT, dpi),
        body_top: scale_logical(LOGICAL_BODY_TOP, dpi),
        body_height: scale_logical(LOGICAL_BODY_HEIGHT, dpi),
        title_font_height: scale_logical(LOGICAL_TITLE_FONT, dpi),
        body_font_height: scale_logical(LOGICAL_BODY_FONT, dpi),
    }
}

/// 计算浮层在工作区（`left, top, right, bottom`）右下角的左上角坐标；
/// 多显示器负坐标（主屏左侧显示器）同样适用，工作区过小时贴左上边界不回绕。
pub fn bottom_right_position(
    work_area: (i32, i32, i32, i32),
    width: i32,
    height: i32,
    margin: i32,
) -> (i32, i32) {
    let (left, top, right, bottom) = work_area;
    let x = (right - width - margin).max(left);
    let y = (bottom - height - margin).max(top);
    (x, y)
}

/// 浮层句柄：持有独立窗口线程与待显示内容槽；`show*` 非阻塞（仅写入共享槽 + 投递线程消息）。
#[derive(Debug)]
pub struct ToastOverlay {
    thread_id: u32,
    pending: Arc<Mutex<Option<ToastPayload>>>,
    alive: Arc<AtomicBool>,
}

impl ToastOverlay {
    /// 启动浮层窗口线程并等待其就绪（注册窗口类 + 创建隐藏分层窗口）。
    pub fn start() -> Result<Self, ApiError> {
        let pending: Arc<Mutex<Option<ToastPayload>>> = Arc::new(Mutex::new(None));
        let alive = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<u32, String>>(1);
        let pending_thread = Arc::clone(&pending);
        let alive_thread = Arc::clone(&alive);

        std::thread::Builder::new()
            .name("macrobridge-overlay-toast".to_string())
            .spawn(move || {
                crate::win32::overlay_toast::run_message_loop(pending_thread, ready_tx);
                alive_thread.store(false, Ordering::Release);
            })
            .map_err(|e| {
                ApiError::new(
                    "OVERLAY_TOAST_INIT_FAILED",
                    format!("创建方案切换提示浮层线程失败：{e}"),
                )
            })?;

        match ready_rx.recv_timeout(OVERLAY_READY_TIMEOUT) {
            Ok(Ok(thread_id)) => {
                alive.store(true, Ordering::Release);
                Ok(Self {
                    thread_id,
                    pending,
                    alive,
                })
            }
            Ok(Err(message)) => Err(ApiError::new("OVERLAY_TOAST_INIT_FAILED", message)),
            Err(_) => Err(ApiError::new(
                "OVERLAY_TOAST_INIT_FAILED",
                "等待方案切换提示浮层初始化超时",
            )),
        }
    }

    /// 浮层窗口线程当前是否存活。
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// 显示「已切换方案：<方案名>」浮层；非阻塞，可被后续调用立即顶替并重置停留时长。
    pub fn show_profile_switched(&self, profile_name: &str) {
        self.show(PROFILE_SWITCH_TITLE, profile_name);
    }

    /// 显示自定义标题/正文浮层；线程已停止或共享槽中毒时静默忽略（绝不影响方案切换主流程）。
    pub fn show(&self, title: &str, body: &str) {
        if !self.alive.load(Ordering::Acquire) {
            return;
        }
        if let Ok(mut guard) = self.pending.lock() {
            *guard = Some(ToastPayload {
                title: title.to_string(),
                body: body.to_string(),
            });
        }
        let _ = crate::win32::overlay_toast::post_show(self.thread_id);
    }
}

impl Drop for ToastOverlay {
    fn drop(&mut self) {
        if self.alive.swap(false, Ordering::AcqRel) {
            let _ = crate::win32::overlay_toast::post_quit(self.thread_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_logical_rounds_half_up_and_clamps_dpi() {
        assert_eq!(scale_logical(20, 96), 20);
        assert_eq!(scale_logical(20, 192), 40);
        assert_eq!(scale_logical(15, 144), 23); // 22.5 -> 23
        assert_eq!(scale_logical(20, 10), scale_logical(20, 72));
        assert_eq!(scale_logical(20, 10_000), scale_logical(20, 480));
    }

    #[test]
    fn layout_uses_min_width_and_scales_hit_height() {
        let layout = layout_for_text_widths(96, 60, 120);
        assert_eq!(layout.width, LOGICAL_MIN_WIDTH);
        assert_eq!(layout.height, LOGICAL_HEIGHT);
        assert_eq!(
            layout.text_width,
            LOGICAL_MIN_WIDTH - LOGICAL_TEXT_LEFT - LOGICAL_PAD_RIGHT
        );
        assert!(layout.text_left > layout.dot_left + layout.dot_size);
        assert!(layout.title_top + layout.title_height <= layout.body_top);
        assert!(layout.body_top + layout.body_height <= layout.height);

        let layout_2x = layout_for_text_widths(192, 120, 240);
        assert_eq!(layout_2x.width, LOGICAL_MIN_WIDTH * 2);
        assert_eq!(layout_2x.height, LOGICAL_HEIGHT * 2);
        assert_eq!(layout_2x.body_font_height, LOGICAL_BODY_FONT * 2);
    }

    #[test]
    fn layout_clamps_long_text_to_max_width() {
        let layout = layout_for_text_widths(96, 2_000, 50);
        assert_eq!(layout.width, LOGICAL_MAX_WIDTH);
        let avail = LOGICAL_MAX_WIDTH - LOGICAL_TEXT_LEFT - LOGICAL_PAD_RIGHT;
        assert_eq!(layout.text_width, avail);

        let layout_wide = layout_for_text_widths(96, 300, 50);
        assert_eq!(
            layout_wide.width,
            LOGICAL_TEXT_LEFT + 300 + LOGICAL_PAD_RIGHT
        );
        assert!(layout_wide.width > LOGICAL_MIN_WIDTH && layout_wide.width < LOGICAL_MAX_WIDTH);
    }

    #[test]
    fn bottom_right_position_handles_work_area_offsets_and_negative_monitor_coords() {
        assert_eq!(
            bottom_right_position((0, 0, 1920, 1040), 236, 68, 24),
            (1920 - 236 - 24, 1040 - 68 - 24)
        );
        // 主屏左侧的副屏（负坐标）右下角。
        assert_eq!(
            bottom_right_position((-2560, 0, 0, 1400), 300, 80, 24),
            (-324, 1296)
        );
        // 工作区小于浮层时贴左上边界，不溢出到负方向。
        assert_eq!(
            bottom_right_position((10, 20, 100, 60), 236, 68, 24),
            (10, 20)
        );
    }

    #[test]
    #[ignore = "真机交互测试：会在前台显示器右下角弹出置顶浮层约 5 秒，需人工目视确认显示与自动隐藏"]
    fn manual_overlay_shows_overwrites_and_auto_hides() {
        let overlay = ToastOverlay::start().expect("浮层应能在当前桌面会话启动");
        assert!(overlay.is_alive());
        overlay.show_profile_switched("手动验收方案");
        std::thread::sleep(Duration::from_millis(800));
        // 第二次调用应立即顶替文本并重置停留时长（验证连按切换不被旧定时器提前隐藏）。
        overlay.show(PROFILE_SWITCH_TITLE, "第二次覆盖显示（应再停留 2.5 秒）");
        std::thread::sleep(Duration::from_millis(300));
        let (ex_style, visible) =
            crate::win32::overlay_toast::overlay_window_style_for_test().expect("浮层窗口应已创建");
        let required = windows::Win32::UI::WindowsAndMessaging::WS_EX_TOPMOST.0
            | windows::Win32::UI::WindowsAndMessaging::WS_EX_LAYERED.0
            | windows::Win32::UI::WindowsAndMessaging::WS_EX_TOOLWINDOW.0
            | windows::Win32::UI::WindowsAndMessaging::WS_EX_NOACTIVATE.0
            | windows::Win32::UI::WindowsAndMessaging::WS_EX_TRANSPARENT.0;
        assert_eq!(
            ex_style & required,
            required,
            "浮层必须同时具备置顶/分层/工具窗/不激活/点击穿透样式"
        );
        assert!(visible, "show 后浮层应可见");
        std::thread::sleep(Duration::from_millis(3_200));
        let (_, visible_after) = crate::win32::overlay_toast::overlay_window_style_for_test()
            .expect("浮层窗口应仍然存在（仅隐藏不销毁）");
        assert!(!visible_after, "停留时长到期后浮层应自动隐藏");
        assert!(overlay.is_alive());
    }
}
