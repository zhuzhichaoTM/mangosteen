//! Windows 文档转换差异实现（PowerShell + Word COM 自动化）。

use crate::docconv::ConvertCommand;
use std::path::Path;

pub fn convert_command(path: &Path, ext: &str) -> Option<ConvertCommand> {
    let p = path.display().to_string();
    if matches!(ext, "doc" | "docx" | "rtf") {
        return Some(ConvertCommand {
            program: "powershell".to_string(),
            args: vec![
                "-NoProfile".to_string(),
                "-Command".to_string(),
                format!(
                    "$w=New-Object -ComObject Word.Application; $w.Visible=$false; \
                     $d=$w.Documents.Open('{p}'); $d.Content.Text; \
                     $d.Close(); $w.Quit()"
                ),
            ],
            method: format!("Word COM 转换 .{ext} → 纯文本"),
        });
    }
    None
}

pub fn candidate_tools() -> &'static [&'static str] {
    &["powershell"]
}

pub fn supported_exts() -> &'static [&'static str] {
    &["doc", "docx", "rtf"]
}

pub fn missing_tool_hint(ext: &str) -> String {
    format!(
        "无法提取 .{ext} 文件：需要安装 Microsoft Word（走 COM 自动化）。\n\
         或把内容另存为 .txt / .md 后再上传"
    )
}
