#![allow(unsafe_code)]

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MsgWaitForMultipleObjectsEx, PeekMessageW, PostThreadMessageW,
    TranslateMessage, MSG, MWMO_NONE, PM_NOREMOVE, PM_REMOVE, QS_ALLINPUT, QS_ALLPOSTMESSAGE,
    QUEUE_STATUS_FLAGS,
};

pub(crate) struct PeekedMessage(pub MSG);

impl PeekedMessage {
    pub fn message(&self) -> u32 {
        self.0.message
    }

    pub fn w_param(&self) -> usize {
        self.0.wParam.0
    }
}

pub(crate) fn current_thread_id() -> u32 {
    // SAFETY: GetCurrentThreadId 无参数且仅返回当前线程 ID，不访问内存指针。
    unsafe { GetCurrentThreadId() }
}

pub(crate) fn force_create_message_queue() {
    let mut msg = MSG::default();
    // SAFETY: &mut msg 指向栈上有效 MSG 结构；PM_NOREMOVE 只创建队列并窥视消息，不移除队列中的消息。
    unsafe {
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
    }
}

pub(crate) fn peek_next_message() -> Option<PeekedMessage> {
    let mut msg = MSG::default();
    // SAFETY: &mut msg 指向栈上有效且初始化为零的 MSG；PM_REMOVE 从本线程消息队列移除一条消息。
    let got = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() };
    if got {
        Some(PeekedMessage(msg))
    } else {
        None
    }
}

pub(crate) fn translate_and_dispatch(msg: &PeekedMessage) {
    // SAFETY: msg.0 来自本线程 PeekMessageW 成功返回的完整 MSG，同步传递给 TranslateMessage 与 DispatchMessageW 合法。
    unsafe {
        let _ = TranslateMessage(&msg.0);
        let _ = DispatchMessageW(&msg.0);
    }
}

pub(crate) fn post_thread_message(tid: u32, msg: u32, w_param: usize, l_param: isize) -> bool {
    // SAFETY: tid 为目标线程 ID，w_param/l_param 均按无指针整数语义传递；PostThreadMessageW 不持有该指针。
    unsafe { PostThreadMessageW(tid, msg, WPARAM(w_param), LPARAM(l_param)).is_ok() }
}

pub(crate) fn wait_message_or_timeout(timeout_ms: u32) {
    let mask = QUEUE_STATUS_FLAGS(QS_ALLINPUT.0 | QS_ALLPOSTMESSAGE.0);
    // SAFETY: phandles 传 None 表示不等待额外内核句柄；仅阻塞等待当前线程消息队列状态或超时返回。
    unsafe {
        let _ = MsgWaitForMultipleObjectsEx(None, timeout_ms, mask, MWMO_NONE);
    }
}
