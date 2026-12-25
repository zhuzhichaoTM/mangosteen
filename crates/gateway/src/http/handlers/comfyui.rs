//! ComfyUI 协议的少量共享工具（URL 编码 / 内容类型推断）。
//!
//! 生成请求的处理已平台化到 `handlers/media.rs`：那里只调用
//! `crate::media::MediaProvider`，不认识 ComfyUI。本文件保留的工具供
//! ComfyUI provider 复用，不含任何路由 handler。

/// 极简 URL 编码（文件名通常只含 ASCII/中文/点/横线，转义 % ? & 空格）。
pub(crate) fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' | b'/' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// 从文件名推断图像内容类型（ComfyUI provider 下载时用）。
pub(crate) fn image_content_type(filename: &str) -> String {
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else {
        "image/jpeg"
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urlencode_escapes_special_chars() {
        assert_eq!(urlencode("a b/c.png"), "a%20b/c.png");
        assert_eq!(
            urlencode("mangosteen_h3_00001.mp4"),
            "mangosteen_h3_00001.mp4"
        );
        assert_eq!(urlencode("a?b&c"), "a%3Fb%26c");
    }

    #[test]
    fn image_content_type_detection() {
        assert_eq!(image_content_type("x.PNG"), "image/png");
        assert_eq!(image_content_type("x.webp"), "image/webp");
        assert_eq!(image_content_type("x.jpeg"), "image/jpeg");
        assert_eq!(image_content_type("x.mp4"), "image/jpeg");
    }
}
