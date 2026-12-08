//! 其它平台（非 macOS/Linux/Windows）文档转换兜底：无可用工具。

use crate::docconv::ConvertCommand;
use std::path::Path;

pub fn convert_command(_path: &Path, _ext: &str) -> Option<ConvertCommand> {
    None
}

pub fn candidate_tools() -> &'static [&'static str] {
    &[]
}

pub fn supported_exts() -> &'static [&'static str] {
    &[]
}

pub fn missing_tool_hint(ext: &str) -> String {
    format!("当前平台不支持提取 .{ext} 文件")
}
