//! macOS 文档转换差异实现（textutil 为系统自带转换器）。

use crate::docconv::ConvertCommand;
use std::path::Path;

pub fn convert_command(path: &Path, ext: &str) -> Option<ConvertCommand> {
    let p = path.display().to_string();
    if matches!(
        ext,
        "doc" | "docx" | "rtf" | "html" | "htm" | "odt" | "wordml"
    ) {
        return Some(ConvertCommand {
            program: "textutil".to_string(),
            args: vec![
                "-convert".to_string(),
                "txt".to_string(),
                "-stdout".to_string(),
                p,
            ],
            method: format!("textutil 转换 .{ext} → 纯文本"),
        });
    }
    // 表格 / 演示 / PDF：macOS 无自带命令行工具
    None
}

pub fn candidate_tools() -> &'static [&'static str] {
    &["textutil"]
}

pub fn supported_exts() -> &'static [&'static str] {
    &["doc", "docx", "rtf", "html", "htm", "odt", "wordml"]
}

pub fn missing_tool_hint(ext: &str) -> String {
    format!(
        "无法提取 .{ext} 文件：当前系统缺少可用的转换工具。\n\
         · doc/docx/rtf/html/odt 应可用系统自带的 textutil\n\
         · pdf / 表格 / 演示文稿 macOS 无自带命令行工具，\
         可先另存为 .txt 或 .md 再上传"
    )
}
