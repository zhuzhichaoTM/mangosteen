//! ComfyUI HTTP API 协议工具（MiniMax-H3 7 作者工作流路径）。
//!
//! 归属：**第二层 · API 网关**（协议适配，不实现推理）。
//!
//! 仅保留通用协议工具：`decode_data_url` / `upload_image` / `submit_prompt` /
//! `http_get_local` / `http_get_local_bytes` / `history_output_filename`。
//! 7 作者工作流内嵌、UI→API 转换与 5/10/15s 时长归一化见
//! [`crate::media::comfyui_workflow`]；旧的 4 个自造简化工作流构建器已删除。

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use mangosteen_core::{MnError, MnResult};
use serde_json::{json, Value};

pub fn decode_data_url(url: &str) -> MnResult<(String, Vec<u8>)> {
    let (mime, b64) = url
        .strip_prefix("data:")
        .and_then(|s| s.split_once(','))
        .ok_or_else(|| MnError::bad_request("图片需为 data URL（data:image/...;base64,...）"))?;
    let ext = mime
        .strip_prefix("image/")
        .unwrap_or("png")
        .split(';')
        .next()
        .unwrap_or("png")
        .to_string();
    let b64 = b64.trim();
    // 手写 base64 解码（避免引入依赖）：每 4 字符 -> 3 字节。
    let dec = |c: u8| -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let bytes = b64.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    let mut i = 0;
    while i + 4 <= bytes.len() {
        let a = dec(bytes[i]).ok_or_else(|| MnError::bad_request("图片 data URL 非合法 base64"))?;
        let b =
            dec(bytes[i + 1]).ok_or_else(|| MnError::bad_request("图片 data URL 非合法 base64"))?;
        let c = if bytes[i + 2] == b'=' {
            0
        } else {
            dec(bytes[i + 2]).ok_or_else(|| MnError::bad_request("图片 data URL 非合法 base64"))?
        };
        let d = if bytes[i + 3] == b'=' {
            0
        } else {
            dec(bytes[i + 3]).ok_or_else(|| MnError::bad_request("图片 data URL 非合法 base64"))?
        };
        out.push((a << 2) | (b >> 4));
        if bytes[i + 2] != b'=' {
            out.push((b << 4) | (c >> 2));
        }
        if bytes[i + 3] != b'=' {
            out.push((c << 6) | d);
        }
        i += 4;
    }
    if out.is_empty() {
        return Err(MnError::bad_request("图片 data URL 解码后为空"));
    }
    Ok((ext, out))
}

/// 上传图片到 ComfyUI `/upload/image`（multipart/form-data，手写避免依赖），
/// 返回 ComfyUI 侧保存的文件名（供 `LoadImage` 节点引用）。
pub fn upload_image(base_url: &str, name: &str, bytes: &[u8]) -> MnResult<String> {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    let url = format!("{}/upload/image", base_url.trim_end_matches('/'));
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| MnError::bad_request(format!("ComfyUI 地址非 HTTP：{url}")))?;
    let (authority, path_only) = rest
        .split_once('/')
        .map(|(a, p)| (a, format!("/{p}")))
        .unwrap_or((rest, "/".to_string()));
    let (host, port) = authority
        .rsplit_once(':')
        .and_then(|(h, p)| p.parse::<u16>().ok().map(|port| (h, port)))
        .unwrap_or((authority, 80));
    let boundary = "----mangosteen_i2v_boundary";
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"image\"; filename=\"{name}\"\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let mut stream = TcpStream::connect((host, port)).map_err(|e| MnError::Network {
        stage: "连接 ComfyUI 上传图片".to_string(),
        reason: format!("无法连接 {host}:{port}：{e}"),
    })?;
    stream.set_read_timeout(Some(Duration::from_secs(60))).ok();
    let req = format!(
        "POST {path_only} HTTP/1.1\r\nHost: {authority}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream
        .write_all(req.as_bytes())
        .and_then(|_| stream.write_all(&body))
        .map_err(|e| MnError::Network {
            stage: "上传图片到 ComfyUI".to_string(),
            reason: e.to_string(),
        })?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| MnError::Network {
        stage: "读取 ComfyUI 上传响应".to_string(),
        reason: e.to_string(),
    })?;
    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| MnError::Network {
            stage: "解析 ComfyUI 上传响应".to_string(),
            reason: "响应缺少头部分隔".to_string(),
        })?;
    let head = String::from_utf8_lossy(&raw[..sep]);
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    if !(200..300).contains(&status) {
        return Err(MnError::Network {
            stage: "上传图片到 ComfyUI".to_string(),
            reason: format!("/upload/image 返回 {status}"),
        });
    }
    let body_text = String::from_utf8_lossy(&raw[sep + 4..]);
    let saved = serde_json::from_str::<Value>(&body_text)
        .ok()
        .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(str::to_string))
        .unwrap_or_else(|| name.to_string());
    Ok(saved)
}

/// 提交工作流到 ComfyUI `/prompt`，返回 `prompt_id`。
pub fn submit_prompt(base_url: &str, workflow: &Value) -> MnResult<String> {
    let body = json!({"prompt": workflow});
    let body_bytes = serde_json::to_vec(&body)
        .map_err(|e| MnError::bad_request(format!("工作流 JSON 序列化失败：{e}")))?;
    let url = format!("{}/prompt", base_url.trim_end_matches('/'));
    let (status, text) =
        crate::http::upstream::http_post_json(&url, &body_bytes, Duration::from_secs(30))?;
    if !(200..300).contains(&status) {
        return Err(MnError::Network {
            stage: "提交 ComfyUI 工作流".to_string(),
            reason: format!("ComfyUI /prompt 返回 {status}：{}", truncate(&text, 500)),
        });
    }
    let id = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| {
            v.get("prompt_id")
                .and_then(|p| p.as_str())
                .map(str::to_string)
        })
        .ok_or_else(|| MnError::Network {
            stage: "提交 ComfyUI 工作流".to_string(),
            reason: format!("ComfyUI 未返回 prompt_id：{}", truncate(&text, 200)),
        })?;
    Ok(id)
}

/// 极简 HTTP GET（上游是本地隧道 `127.0.0.1`，无 TLS）。
/// 用于 ComfyUI `/history/{id}` 与 `/view`。
pub fn http_get_local(base_url: &str, path: &str) -> MnResult<(u16, Vec<u8>)> {
    let url = format!("{}{}", base_url.trim_end_matches('/'), path);
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| MnError::bad_request(format!("ComfyUI 地址非 HTTP：{url}")))?;
    let (authority, path_only) = rest
        .split_once('/')
        .map(|(a, p)| (a, format!("/{p}")))
        .unwrap_or((rest, "/".to_string()));
    let (host, port) = authority
        .rsplit_once(':')
        .and_then(|(h, p)| p.parse::<u16>().ok().map(|port| (h, port)))
        .unwrap_or((authority, 80));

    let mut stream = TcpStream::connect((host, port)).map_err(|e| MnError::Network {
        stage: "连接 ComfyUI".to_string(),
        reason: format!("无法连接 {host}:{port}：{e}"),
    })?;
    stream.set_read_timeout(Some(Duration::from_secs(30))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(30))).ok();
    let request =
        format!("GET {path_only} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|e| MnError::Network {
            stage: "请求 ComfyUI".to_string(),
            reason: e.to_string(),
        })?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| MnError::Network {
        stage: "读取 ComfyUI 响应".to_string(),
        reason: e.to_string(),
    })?;
    crate::http::upstream::parse_http_response(&raw)
        .map(|(status, text)| (status, text.into_bytes()))
}

/// 二进制安全的 GET（用于 `/view` 下载 MP4/图片）：响应体原样返回，不经
/// UTF-8 字符串转换。注意 `parse_http_response` 用 `from_utf8_lossy`，会把
/// 二进制里的非 UTF-8 字节替换成 U+FFFD（3 字节）导致文件膨胀损坏。
pub fn http_get_local_bytes(base_url: &str, path: &str) -> MnResult<(u16, Vec<u8>)> {
    let url = format!("{}{}", base_url.trim_end_matches('/'), path);
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| MnError::bad_request(format!("ComfyUI 地址非 HTTP：{url}")))?;
    let (authority, path_only) = rest
        .split_once('/')
        .map(|(a, p)| (a, format!("/{p}")))
        .unwrap_or((rest, "/".to_string()));
    let (host, port) = authority
        .rsplit_once(':')
        .and_then(|(h, p)| p.parse::<u16>().ok().map(|port| (h, port)))
        .unwrap_or((authority, 80));

    let mut stream = TcpStream::connect((host, port)).map_err(|e| MnError::Network {
        stage: "连接 ComfyUI".to_string(),
        reason: format!("无法连接 {host}:{port}：{e}"),
    })?;
    stream.set_read_timeout(Some(Duration::from_secs(60))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(30))).ok();
    let request =
        format!("GET {path_only} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|e| MnError::Network {
            stage: "请求 ComfyUI".to_string(),
            reason: e.to_string(),
        })?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| MnError::Network {
        stage: "读取 ComfyUI 响应".to_string(),
        reason: e.to_string(),
    })?;

    // 按字节定位头部/正文分隔（"\r\n\r\n"），头部解析状态行，正文原样返回。
    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| MnError::Network {
            stage: "解析 ComfyUI 响应".to_string(),
            reason: "响应缺少头部与正文分隔".to_string(),
        })?;
    let head = String::from_utf8_lossy(&raw[..sep]);
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| MnError::Network {
            stage: "解析 ComfyUI 响应".to_string(),
            reason: "无法解析状态行".to_string(),
        })?;
    let body = raw[sep + 4..].to_vec();
    Ok((status, body))
}

/// 查询任务状态：返回 `Some(filename)` 表示完成，None 表示仍在运行。
pub fn history_output_filename(base_url: &str, prompt_id: &str) -> MnResult<Option<String>> {
    let (status, body) = http_get_local(base_url, &format!("/history/{prompt_id}"))?;
    if status != 200 {
        return Err(MnError::Network {
            stage: "查询 ComfyUI 任务状态".to_string(),
            reason: format!("/history/{prompt_id} 返回 {status}"),
        });
    }
    let text = String::from_utf8_lossy(&body);
    let value: Value = serde_json::from_str(&text).map_err(|e| MnError::Network {
        stage: "解析 ComfyUI 任务状态".to_string(),
        reason: format!("history JSON 非法：{e}"),
    })?;
    let Some(entry) = value.get(prompt_id) else {
        return Ok(None);
    };
    let Some(outputs) = entry.get("outputs") else {
        return Ok(None);
    };
    // 遍历节点的 images/gifs 输出，找第一个文件名
    let Some(output_map) = outputs.as_object() else {
        return Ok(None);
    };
    for node in output_map.values() {
        for key in ["images", "gifs", "videos"] {
            if let Some(items) = node.get(key).and_then(|v| v.as_array()) {
                if let Some(name) = items
                    .first()
                    .and_then(|i| i.get("filename"))
                    .and_then(|f| f.as_str())
                {
                    return Ok(Some(name.to_string()));
                }
            }
        }
    }
    Ok(None)
}

/// 截断文本（错误消息里限制长度）。
fn truncate(s: &str, max: usize) -> &str {
    if s.chars().count() <= max {
        s
    } else {
        &s[..s.char_indices().nth(max).map(|(i, _)| i).unwrap_or(s.len())]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_data_url_handles_png_header_and_padding() {
        let url = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFAAH/q842iQAAAABJRU5ErkJggg==";
        let (ext, bytes) = decode_data_url(url).unwrap();
        assert_eq!(ext, "png");
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        assert!(bytes.len() > 60);
    }

    #[test]
    fn truncate_limits_unicode() {
        assert_eq!(truncate("hello", 3), "hel");
        assert_eq!(truncate("中文测试", 2), "中文");
        assert_eq!(truncate("short", 100), "short");
    }
}
