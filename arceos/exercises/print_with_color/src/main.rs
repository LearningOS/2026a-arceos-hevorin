#![cfg_attr(feature = "axstd", no_std)]
#![cfg_attr(feature = "axstd", no_main)]

#[cfg(feature = "axstd")]
use axstd::println;

/// ANSI 转义序列，用于给控制台输出着色。
///
/// 格式为 `ESC [ 参数 m`，其中 `ESC` 是 `\u{1B}`（0x1B，即十进制 27）。
/// 参数 `30`~`37` 表示前景色，`0` 表示重置所有属性。
///
/// 这类序列由终端解释，内核只是把它们当普通字节经串口发给 QEMU，
/// 因此无需在 ArceOS 侧做任何解析。
#[cfg(feature = "axstd")]
mod color {
    /// 绿色前景
    pub const GREEN: &str = "\u{1B}[32m";
    /// 重置所有属性。彩色输出后必须紧跟此码，否则后续输出会继承该颜色，
    /// 甚至连退出 QEMU 后的 shell 提示符都会被染色。
    pub const RESET: &str = "\u{1B}[0m";
}

#[cfg_attr(feature = "axstd", no_mangle)]
fn main() {
    // 颜色码与重置码写在同一条 println! 中，保证整行输出连续，
    // 不会因中间插入其它输出而导致颜色泄漏到控制台后续内容。
    println!(
        "{}[WithColor]: Hello, Arceos!{}",
        color::GREEN,
        color::RESET
    );
}
