//! Linux 文档转换差异实现（pdftotext / pandoc）。

use crate::docconv::ConvertCommand;
use std::path::Path;

pub fn convert_command(path: &Path, ext: &str) -> Option<ConvertCommand> {
    let p = path.display().to_string();
    if ext == "pdf" {
        return Some(ConvertCommand {
            program: "pdftotext".to_string(),
            args: vec![
                "-layout".to_string(),
                "-enc".to_string(),
                "UTF-8".to_string(),
                p,
                "-".to_string(),
            ],
            method: "pdftotext 转换 .pdf → 纯文本".to_string(),
        });
    }
    if matches!(ext, "doc" | "docx" | "odt" | "rtf") {
        return Some(ConvertCommand {
            program: "pandoc".to_string(),
            args: vec![p, "-t".to_string(), "plain".to_string()],
            method: format!("pandoc 转换 .{ext} → 纯文本"),
        });
    }
    None
}

pub fn candidate_tools() -> &'static [&'static str] {
    &["pdftotext", "pandoc", "antiword"]
}

pub fn supported_exts() -> &'static [&'static str] {
    &["pdf", "doc", "docx", "odt", "rtf"]
}

pub fn missing_tool_hint(ext: &str) -> String {
    format!(
        "无法提取 .{ext} 文件：缺少转换工具。\n\
         · PDF 需要 poppler-utils：apt install poppler-utils\n\
         · Office 文档需要 pandoc：apt install pandoc\n\
         或把内容另存为 .txt / .md 后再上传"
    )
}
