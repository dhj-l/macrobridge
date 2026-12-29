//! `windows` crate 结构体布局编译期信息（PRD 11.3：x64 下 `size_of::<INPUT>() == 40`）。

use windows::Win32::UI::Input::KeyboardAndMouse::INPUT;

pub fn input_struct_size() -> usize {
    std::mem::size_of::<INPUT>()
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(
    std::mem::size_of::<INPUT>() == 40,
    "x64 Windows 下 INPUT 必须为 40 字节（windows-rs 官方布局）"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_size_matches_prd() {
        #[cfg(target_pointer_width = "64")]
        assert_eq!(input_struct_size(), 40);
    }
}
