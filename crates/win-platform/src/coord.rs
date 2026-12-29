//! PRD 9.8 绝对坐标到 Windows `SendInput` `0..=65535` 归一化坐标的转换公式（纯逻辑，无 Win32 依赖，可跨平台单测）。

/// `MoveMouseTo` 的 `0..65535` 归一化坐标直通到 `SendInput` 绝对坐标空间（clamp 到 `0..=65535`）。
pub fn ghub_normalized_to_sendinput(x: f64, y: f64) -> (u16, u16) {
    let nx = round_clamp_0_65535(x);
    let ny = round_clamp_0_65535(y);
    (nx, ny)
}

/// `MoveMouseToVirtual` 虚拟桌面像素坐标 -> `0..=65535` 归一化坐标。
///
/// 严格按 PRD 9.8 公式：`round(((x - left) / max(1, width - 1)) * 65535)`，clamp 到 `0..=65535`。
pub fn virtual_pixels_to_normalized(
    x: f64,
    y: f64,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> (u16, u16) {
    let denom_w = (f64::from(width) - 1.0).max(1.0);
    let denom_h = (f64::from(height) - 1.0).max(1.0);
    let nx_f = ((x - f64::from(left)) / denom_w) * 65_535.0;
    let ny_f = ((y - f64::from(top)) / denom_h) * 65_535.0;
    (round_clamp_0_65535(nx_f), round_clamp_0_65535(ny_f))
}

fn round_clamp_0_65535(v: f64) -> u16 {
    if !v.is_finite() || v <= 0.0 {
        0
    } else if v >= 65_535.0 {
        65_535
    } else {
        v.round() as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_types::CoordSpace;

    #[test]
    fn virtual_pixels_negative_origin_and_clamp() {
        // 双显示器虚拟桌面：左边界 -1920，总宽 3840（1920 + 1920），左屏左边缘 -> 0，左屏右边缘 1919 -> 65535
        let (nx_left, _) = virtual_pixels_to_normalized(-1920.0, 0.0, -1920, 0, 3840, 1080);
        assert_eq!(nx_left, 0);
        let (nx_mid, _) = virtual_pixels_to_normalized(1919.0, 0.0, -1920, 0, 3840, 1080);
        assert_eq!(nx_mid, 65_535);

        // 超出范围 clamp
        let (clamp_lo, _) = virtual_pixels_to_normalized(-10_000.0, 0.0, 0, 0, 1920, 1080);
        assert_eq!(clamp_lo, 0);
        let (clamp_hi, _) = virtual_pixels_to_normalized(99_999.0, 0.0, 0, 0, 1920, 1080);
        assert_eq!(clamp_hi, 65_535);

        // 退化宽高 max(1, width-1) 不除零
        let (deg, _) = virtual_pixels_to_normalized(10.0, 10.0, 0, 0, 1, 0);
        assert_eq!(deg, 65_535);

        assert_eq!(ghub_normalized_to_sendinput(0.0, 65_535.0), (0, 65_535));
        assert_eq!(ghub_normalized_to_sendinput(-5.0, 70_000.0), (0, 65_535));

        // 枚举类型 JSON 精确名称
        assert_eq!(
            serde_json::to_value(CoordSpace::GHubNormalized65535).unwrap(),
            "gHubNormalized65535"
        );
        assert_eq!(
            serde_json::to_value(CoordSpace::VirtualDesktopPixels).unwrap(),
            "virtualDesktopPixels"
        );
    }
}
