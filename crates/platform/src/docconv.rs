//! 富文档转换命令选择（平台差异已按 OS 目录隔离）。
//!
//! 归属：**平台适配层**。
//!
//! ## 目录隔离（2026-12-08）
//!
//! 各平台的转换工具差异（macOS `textutil` / Linux `pdftotext`+`pandoc` /
//! Windows PowerShell+Word COM）实现在 `src/os/{macos,linux,windows,other}/docconv.rs`，
//! 通过 `#[cfg(target_os)]` 在 `src/os/mod.rs` 编译期选择——交叉编译时
//! 只把目标平台的差异代码编进发布件。
//!
//! 本文件只保留公共数据结构与平台无关的统一入口（纯转发），无 `cfg` 分支。

use std::path::Path;

/// 一次转换调用的描述。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertCommand {
    /// 可执行程序
    pub program: String,
    /// 参数列表
    pub args: Vec<String>,
    /// 人类可读的方式说明（用于 UI 展示「怎么读出来的」）
    pub method: String,
}

/// 按文件扩展名选择转换命令。
///
/// 返回 `None` 表示当前平台没有可用工具处理该格式——调用方应把
/// 「为什么不行 + 该装什么」告诉用户，而不是静默失败。
pub fn convert_command(path: &Path, ext: &str) -> Option<ConvertCommand> {
    crate::os::docconv_impl::convert_command(path, ext)
}

/// 当前平台可能用于富文档转换的工具名（供 UI 提前告知能力边界）。
pub fn candidate_tools() -> &'static [&'static str] {
    crate::os::docconv_impl::candidate_tools()
}

/// 本平台支持的富文档扩展名。
pub fn supported_exts() -> &'static [&'static str] {
    crate::os::docconv_impl::supported_exts()
}

/// 缺工具时给用户的可执行建议。
pub fn missing_tool_hint(ext: &str) -> String {
    crate::os::docconv_impl::missing_tool_hint(ext)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_uses_textutil_for_office() {
        if !cfg!(target_os = "macos") {
            return;
        }
        let c = convert_command(Path::new("/tmp/a.docx"), "docx").unwrap();
        assert_eq!(c.program, "textutil");
        assert!(c.args.iter().any(|a| a == "-stdout"));
        assert!(c.method.contains("docx"));
    }

    #[test]
    fn macos_has_no_pdf_tool() {
        if !cfg!(target_os = "macos") {
            return;
        }
        // macOS 无自带 pdftotext：应明确返回 None，由调用方给出指引
        assert!(convert_command(Path::new("/tmp/a.pdf"), "pdf").is_none());
    }

    #[test]
    fn unsupported_ext_returns_none() {
        assert!(convert_command(Path::new("/tmp/a.xyz"), "xyz").is_none());
    }

    #[test]
    fn candidate_tools_not_empty_on_known_platforms() {
        if cfg!(any(
            target_os = "macos",
            target_os = "linux",
            target_os = "windows"
        )) {
            assert!(!candidate_tools().is_empty());
            assert!(!supported_exts().is_empty());
        }
    }

    #[test]
    fn hint_mentions_extension() {
        let h = missing_tool_hint("pdf");
        assert!(h.contains("pdf"));
    }
}
