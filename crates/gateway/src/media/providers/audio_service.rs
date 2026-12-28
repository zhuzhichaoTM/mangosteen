//! audio-service 媒体 provider（OpenAI 兼容 ASR / TTS 透传）。
//!
//! 所有音频后端专属知识（multipart 转写、JSON 合成、二进制音频响应）
//! 封闭在本文件；网关 handler / router 只认 [`crate::media::provider::AudioEndpoint`]，
//! 不出现任何具体后端字面量（军规二 / 网关唯一收口）。

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use mangosteen_core::{MnError, MnResult};

use crate::media::model::{GenerationRequest, JobStatus, MediaAsset, MediaJob, Modality};
use crate::media::provider::{AudioEndpoint, MediaProvider, ProviderContext};

#[derive(Debug, Default)]
pub struct AudioServiceProvider;

impl MediaProvider for AudioServiceProvider {
    fn id(&self) -> &'static str {
        "audio-service"
    }

    fn modalities(&self) -> &'static [Modality] {
        &[Modality::Audio]
    }

    fn submit(
        &self,
        _ctx: &ProviderContext,
        _modality: Modality,
        _req: &GenerationRequest,
    ) -> MnResult<String> {
        Err(MnError::bad_request(
            "audio-service 使用 OpenAI 风格同步音频端点，不提交异步生成任务",
        ))
    }

    fn status(&self, _job: &MediaJob) -> MnResult<JobStatus> {
        Err(MnError::bad_request("audio-service 无异步任务状态"))
    }

    fn fetch(&self, _job: &MediaJob) -> MnResult<MediaAsset> {
        Err(MnError::bad_request("audio-service 无异步媒体资产"))
    }

    fn audio_forward(
        &self,
        ctx: &ProviderContext,
        endpoint: AudioEndpoint,
        content_type: &str,
        body: &[u8],
    ) -> MnResult<(u16, Vec<u8>, String)> {
        let base = ctx.base_url.trim_end_matches('/');
        let path = endpoint.path();
        let default_type = match endpoint {
            AudioEndpoint::Speech => "audio/wav",
            AudioEndpoint::Transcriptions | AudioEndpoint::Translations => "application/json",
        };
        post_local_binary(base, path, content_type, body).map(|(status, bytes, mime)| {
            (
                status,
                bytes,
                mime.unwrap_or_else(|| default_type.to_string()),
            )
        })
    }
}

/// 供注册清单取单例（与 provider.rs 的 factory 签名对接）。
pub fn audio_service_provider() -> &'static dyn MediaProvider {
    use std::sync::OnceLock;
    static INSTANCE: OnceLock<AudioServiceProvider> = OnceLock::new();
    INSTANCE.get_or_init(AudioServiceProvider::default)
}

/// 极简二进制安全 HTTP POST（上游为 127.0.0.1 隧道，无 TLS）。
///
/// 保留原始 multipart/form-data 或 JSON 请求体与 Content-Type，不解包重建，
/// 避免音频文件二次编码；响应按字节解析，保证 WAV/MP3/Opus 不被 UTF-8 替换损坏。
fn post_local_binary(
    base_url: &str,
    path: &str,
    content_type: &str,
    body: &[u8],
) -> MnResult<(u16, Vec<u8>, Option<String>)> {
    let rest = base_url
        .strip_prefix("http://")
        .ok_or_else(|| MnError::bad_request(format!("音频服务地址非 HTTP：{base_url}")))?;
    let (authority, _) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = authority
        .rsplit_once(':')
        .and_then(|(h, p)| p.parse::<u16>().ok().map(|port| (h, port)))
        .unwrap_or((authority, 80));

    let mut stream = TcpStream::connect((host, port)).map_err(|e| MnError::Network {
        stage: "连接音频服务".to_string(),
        reason: format!("无法连接 {host}:{port}：{e}"),
    })?;
    stream.set_read_timeout(Some(Duration::from_secs(300))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(60))).ok();

    // Content-Type 来自外部请求头，过滤 CR/LF 防响应头注入。
    let safe_ct: String = content_type
        .chars()
        .filter(|c| *c != '\r' && *c != '\n')
        .collect();
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: {authority}\r\nContent-Type: {safe_ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream
        .write_all(head.as_bytes())
        .and_then(|_| stream.write_all(body))
        .and_then(|_| stream.flush())
        .map_err(|e| MnError::Network {
            stage: "转发音频请求".to_string(),
            reason: e.to_string(),
        })?;

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| MnError::Network {
        stage: "读取音频响应".to_string(),
        reason: e.to_string(),
    })?;
    parse_binary_response(&raw)
}

fn parse_binary_response(raw: &[u8]) -> MnResult<(u16, Vec<u8>, Option<String>)> {
    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| MnError::Network {
            stage: "解析音频响应".to_string(),
            reason: "响应缺少头部与正文分隔".to_string(),
        })?;
    let head = String::from_utf8_lossy(&raw[..sep]);
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(502);
    let mut content_type = None;
    let mut chunked = false;
    for line in head.lines().skip(1) {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        if k.eq_ignore_ascii_case("content-type") {
            content_type = Some(v.trim().to_string());
        } else if k.eq_ignore_ascii_case("transfer-encoding")
            && v.to_ascii_lowercase().contains("chunked")
        {
            chunked = true;
        }
    }
    let payload = &raw[sep + 4..];
    let bytes = if chunked {
        decode_chunked_bytes(payload)
    } else {
        payload.to_vec()
    };
    Ok((status, bytes, content_type))
}

fn decode_chunked_bytes(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < input.len() {
        let line_end = match input[pos..].windows(2).position(|w| w == b"\r\n") {
            Some(i) => pos + i,
            None => break,
        };
        let size_line = String::from_utf8_lossy(&input[pos..line_end]);
        let Ok(size) = usize::from_str_radix(size_line.split(';').next().unwrap_or("").trim(), 16)
        else {
            break;
        };
        pos = line_end + 2;
        if size == 0 {
            break;
        }
        if pos + size > input.len() {
            break;
        }
        out.extend_from_slice(&input[pos..pos + size]);
        pos += size + 2; // 跳过 chunk 尾部的 CRLF
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_provider_declares_audio_only() {
        let p = audio_service_provider();
        assert_eq!(p.id(), "audio-service");
        assert_eq!(p.modalities(), &[Modality::Audio]);
        assert_eq!(
            AudioEndpoint::Transcriptions.path(),
            "/v1/audio/transcriptions"
        );
        assert_eq!(AudioEndpoint::Translations.path(), "/v1/audio/translations");
        assert_eq!(AudioEndpoint::Speech.path(), "/v1/audio/speech");
    }

    #[test]
    fn parse_binary_response_preserves_audio_bytes() {
        let mut raw =
            b"HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: 4\r\n\r\n".to_vec();
        raw.extend_from_slice(&[0x00, 0xff, 0x10, 0x89]);
        let (status, bytes, mime) = parse_binary_response(&raw).unwrap();
        assert_eq!(status, 200);
        assert_eq!(bytes, vec![0x00, 0xff, 0x10, 0x89]);
        assert_eq!(mime.as_deref(), Some("audio/wav"));
    }

    #[test]
    fn decode_chunked_binary() {
        let raw = b"3\r\n\x00\xff\x10\r\n2\r\n\x89\x50\r\n0\r\n\r\n";
        assert_eq!(
            decode_chunked_bytes(raw),
            vec![0x00, 0xff, 0x10, 0x89, 0x50]
        );
    }

    #[test]
    fn audio_forward_preserves_request_body_and_binary_audio() {
        use std::io::{BufRead, BufReader};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let body_bytes: std::sync::Arc<Vec<u8>> = std::sync::Arc::new(vec![0x52, 0x49, 0x46, 0x46]);
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        let captured_t = captured.clone();
        let body_t = body_bytes.clone();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            let mut len = 0usize;
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if let Some((k, v)) = line.split_once(':') {
                    if k.eq_ignore_ascii_case("content-length") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                }
                if line == "\r\n" {
                    break;
                }
            }
            let mut sent = vec![0u8; len];
            std::io::Read::read_exact(&mut reader, &mut sent).unwrap();
            *captured_t.lock().unwrap() = sent;
            let mut resp =
                b"HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: 4\r\n\r\n".to_vec();
            resp.extend_from_slice(&body_t);
            stream.write_all(&resp).unwrap();
        });
        let req_body =
            b"--b\r\nContent-Disposition: form-data; name=\"file\"\r\n\r\npcm\r\n--b--\r\n";
        let ctx = ProviderContext::new(format!("http://127.0.0.1:{port}"), "kokoro-82m");
        let (status, bytes, mime) = audio_service_provider()
            .audio_forward(
                &ctx,
                AudioEndpoint::Speech,
                "multipart/form-data; boundary=b",
                req_body,
            )
            .unwrap();
        assert_eq!(status, 200);
        assert_eq!(bytes, *body_bytes);
        assert_eq!(mime, "audio/wav");
        assert_eq!(&*captured.lock().unwrap(), req_body);
    }
}
