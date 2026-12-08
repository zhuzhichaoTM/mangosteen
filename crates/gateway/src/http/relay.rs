//! 流式推理直通（SSE relay）。
//!
//! 归属：**第二层 · API Server**。慢生成请求必须边读边转发；这条路径
//! 与普通缓冲响应完全分开，避免把流式退化成「全部生成完再返回」。

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use mangosteen_core::{MnError, MnResult};

use super::{GatewayServer, ParsedRequest, Response};
use crate::http::upstream::{summarize_body, write_chunk};
use crate::protocol;

/// 是否为**流式推理请求**（需要边生成边转发）。
///
/// 判定三件事：POST、推理路由、body 里 `stream: true`。
///
/// 为什么必须单独识别：`Response.body` 是 `Vec<u8>`，天然是
/// 「全部读完再返回」。流式请求若走那条路径，用户要等整段生成完
/// 才看到第一个字——这正是「输出卡顿」的直接原因。
pub(crate) fn is_stream_request(req: &ParsedRequest) -> bool {
    if req.method != "POST" {
        return false;
    }
    if !matches!(
        req.path.as_str(),
        "/v1/chat/completions" | "/v1/completions" | "/v1/messages"
    ) {
        return false;
    }
    serde_json::from_slice::<serde_json::Value>(&req.body)
        .ok()
        .and_then(|v| v.get("stream").and_then(|s| s.as_bool()))
        .unwrap_or(false)
}

impl GatewayServer {
    /// 流式直通：边从上游读、边改写、边写给客户端。
    ///
    /// ## 为什么用 curl 而不是裸 TcpStream
    ///
    /// 上游（llama-server）流式响应是 `Transfer-Encoding: chunked`，
    /// 自己解 chunked 要维护跨块状态机（块头、块尾 CRLF、跨块的块头），
    /// 很容易在边界上出错。`curl --no-buffer` 已经把 chunked 解开、
    /// 按到达顺序输出，而且与项目「HTTP 走系统 curl」的约定一致。
    ///
    /// ## 关键点
    ///
    /// 1. `--no-buffer`：不加这个，curl 会攒满缓冲区才输出，
    ///    流式又变回「等全部完成」；
    /// 2. `--noproxy '*'`：本机常有 `HTTP_PROXY`，回环请求不能走代理；
    /// 3. 每个事件写完立刻 `flush` + `TCP_NODELAY`，否则小包被
    ///    Nagle 算法攒着，看起来像「一顿一顿地出」；
    /// 4. 客户端断开（用户点「停止」/关页面）→ 立刻 kill curl，
    ///    上游写失败就会停止生成，不白烧 CPU。
    pub(crate) fn relay_stream(&self, mut client: TcpStream, req: &ParsedRequest) -> MnResult<()> {
        // 错误必须**回给客户端**。
        //
        // 踩过的坑：早先直接 `?` 把错误抛给 handle_connection，
        // 而那边只是 `return`——客户端看到的是「连接被关闭、没有任何响应」，
        // 前端只能报「网络错误」，完全不知道真正原因是「没有就绪实例」。
        match self.relay_stream_inner(&mut client, req) {
            Ok(()) => Ok(()),
            Err(e) => {
                let _ = client.write_all(&Response::error(&e).to_bytes());
                let _ = client.flush();
                Ok(())
            }
        }
    }

    /// 流式直通的实际实现（错误由 [`Self::relay_stream`] 统一回写）。
    fn relay_stream_inner(&self, client: &mut TcpStream, req: &ParsedRequest) -> MnResult<()> {
        // ---- 选后端 ----
        let model = serde_json::from_slice::<serde_json::Value>(&req.body)
            .ok()
            .and_then(|v| v.get("model").and_then(|m| m.as_str()).map(String::from));
        // P2 速率限制（2026-11-21）：流式路径也接入 token bucket，
        // 防高频流式请求绕过限流。
        if let Some(m) = &model {
            if let Err(retry) = self
                .rate_limiter
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .try_acquire(m)
            {
                let payload = crate::openai::ErrorResponse::bad_request(
                    format!("请求过于频繁，请 {retry}s 后重试"),
                    None,
                );
                let mut resp = crate::http::Response::json(429, &payload);
                resp.headers
                    .push(("Retry-After".to_string(), retry.to_string()));
                let _ = client.write_all(&resp.to_bytes());
                return Ok(());
            }
        }
        let target = self.backend_for_model(model.as_deref())?;

        // ---- Anthropic 路径：出站请求改写为 OpenAI chat/completions ----
        //
        // Claude Code 调 /v1/messages，但上游 llama.cpp 无此端点，直转必失败。
        // 这里把 Anthropic 请求规范化成 OpenAI 请求，URL 改打 chat/completions，
        // 响应侧再由 AnthropicStreamTranslator 转回 Anthropic 事件序列。
        let is_anthropic = req.path == "/v1/messages";
        let (out_body, out_path): (Vec<u8>, &str) = if is_anthropic {
            let parsed: crate::anthropic::MessagesRequest = match serde_json::from_slice(&req.body)
            {
                Ok(r) => r,
                Err(e) => {
                    let err = crate::anthropic::AnthropicErrorResponse::bad_request(format!(
                        "请求体不是合法 MessagesRequest：{e}"
                    ));
                    let _ = client.write_all(&Response::json(400, &err).to_bytes());
                    return Ok(());
                }
            };
            if let Err((p, r)) = parsed.validate() {
                let err = crate::anthropic::AnthropicErrorResponse::bad_request(format!(
                    "参数 `{p}` 非法：{r}"
                ));
                let _ = client.write_all(&Response::json(400, &err).to_bytes());
                return Ok(());
            }
            match protocol::normalize_anthropic_to_openai(&parsed, &target) {
                Ok(r) => match serde_json::to_vec(&r) {
                    Ok(b) => (b, "chat/completions"),
                    Err(e) => {
                        let err = crate::anthropic::AnthropicErrorResponse::bad_request(format!(
                            "序列化失败：{e}"
                        ));
                        let _ = client.write_all(&Response::json(500, &err).to_bytes());
                        return Ok(());
                    }
                },
                Err(e) => {
                    let err = crate::anthropic::AnthropicErrorResponse::from_mn(&e);
                    let _ = client.write_all(&Response::json(400, &err).to_bytes());
                    return Ok(());
                }
            }
        } else {
            (req.body.clone(), req.path.as_str())
        };
        // 推理强度归一化（原始体透传前）：与 protocol::normalize_chat 同款，
        // 防客户端传 high/minimal 触发上游 Jinja 500。
        let out_body = sanitize_reasoning_effort_body(out_body);
        // 上游实名重写（2026-12-05 用户裁决）：Strata 等引擎的 served name
        // 与网关 alias 不一致（Strata 强制 `{family}-custom-{slug}` 前缀），
        // 动态探测 /v1/models 后把请求 model 改写为上游实名；llama.cpp
        // alias 与 model_id 一致时探测结果命中不改写，零影响。
        let out_body = crate::http::upstream_models::rewrite_body_model(
            out_body,
            &crate::http::upstream_models::UpstreamInfo {
                host: target.host.clone(),
                port: target.port,
                api_key: target.api_key.clone(),
                tls: target.tls,
                tls_cert_path: target.tls_cert_path.clone(),
            },
        );
        let url = target.url_for(out_path);

        // P1-3 熔断覆盖（2026-11-19）：流式路径也接入 UpstreamGuard——
        // 熔断打开时直接拒绝（503 + Retry-After），curl 非零退出时
        // 累计失败。此前熔断只覆盖 forward_json（chat/completion），
        // 流式请求可绕过。
        if let Some(retry_after) = self
            .upstream_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retry_after()
        {
            let payload = crate::openai::ErrorResponse::bad_request(
                format!("上游推理服务暂时不可用（熔断中），请 {retry_after}s 后重试"),
                None,
            );
            let mut resp = crate::http::Response::json(503, &payload);
            resp.headers
                .push(("Retry-After".to_string(), retry_after.to_string()));
            let _ = client.write_all(&resp.to_bytes());
            return Ok(());
        }

        // ---- 拉起 curl ----
        let timeout = self.upstream_timeout.max(Duration::from_secs(600));
        let mut cmd = std::process::Command::new("curl");
        cmd.arg("--no-buffer");
        // 统一安全参数（禁重定向，防 Bearer 头随 30x 泄露）。
        for arg in mangosteen_platform::curl::args(timeout.as_secs()) {
            cmd.arg(arg);
        }
        cmd.arg("-X")
            .arg("POST")
            .arg("-H")
            .arg("Content-Type: application/json");
        // safety 分支（改动点 2）：上游启用 --api-key-file 时携带 Bearer。
        // 修复（2026-11-20 实测 401 根因）：curl 的 @file 语法只对
        // --data-binary @file 等选项展开，对 -H header **不展开**——
        // 旧实现把字面量 "Bearer @/tmp/..." 发给上游，必然 401。
        // 改为 argv 明文（本机回环，泄露风险极低）。
        if let Some(key) = &target.api_key {
            cmd.arg("-H").arg(format!("Authorization: Bearer {key}"));
        }
        // https 上游（P1 TLS，自签证书）。P0 证书钉扎：有本地钉扎
        // 证书（{config_dir}/tls/<instance>.crt）时 --cacert 强校验，
        // 防隧道端点 MITM；无则 --insecure 降级（兼容旧台账）。
        if target.tls {
            if let Some(cert) = &target.tls_cert_path {
                cmd.arg("--cacert").arg(cert);
            } else {
                cmd.arg("--insecure");
            }
            // 与 upstream.rs 同款修复（2026-12-04 实测）：--resolve 必须
            // 无条件添加（只要 URL host 是 llama-server）。旧实现只在
            // cacert 有值时加 --resolve，无钉扎证书走 --insecure 分支时
            // URL host=llama-server 无法解析，curl 报
            // (6) Could not resolve host: llama-server，流式推理全挂。
            if let Some(port) = url
                .split("://")
                .nth(1)
                .and_then(|s| s.split('/').next())
                .and_then(|s| s.rsplit_once(':'))
                .map(|(_, p)| p)
            {
                cmd.arg("--resolve")
                    .arg(format!("llama-server:{port}:127.0.0.1"));
            }
        }
        let mut child = cmd
            .arg("--data-binary")
            .arg("@-")
            .arg(&url)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| {
                // spawn 失败：临时 key 文件清理（构造时可能已写入）
                let _ = std::fs::remove_file(
                    std::env::temp_dir().join(format!("mn-key-{}.tmp", std::process::id())),
                );
                MnError::Network {
                    stage: "启动上游转发".to_string(),
                    reason: format!("无法启动 curl：{e}"),
                }
            })?;
        // 临时 key 文件：curl 启动后立即删除（curl 只在启动时读一次 header）
        let _ = std::fs::remove_file(
            std::env::temp_dir().join(format!("mn-key-{}.tmp", std::process::id())),
        );

        // 写请求体后立即关闭 stdin（否则上游一直等 body）
        if let Some(mut si) = child.stdin.take() {
            let _ = si.write_all(&out_body);
        }

        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            self.upstream_guard
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .on_failure();
            return Err(MnError::Network {
                stage: "上游转发".to_string(),
                reason: "无法读取 curl 输出".to_string(),
            });
        };
        let mut reader = BufReader::new(stdout);

        // ---- 先探第一段内容，区分「正常 SSE」与「上游报错」----
        //
        // 不能一上来就写 200 头：如果上游返回的是错误 JSON，
        // 写死 200 会让客户端把错误当成正常流解析，症状是「界面空白」。
        let mut head_lines: Vec<String> = Vec::new();
        let mut is_sse = false;
        loop {
            let mut line = Vec::new();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) => {}
                Err(_) => break,
            }
            let text = String::from_utf8_lossy(&line)
                .trim_end_matches(['\r', '\n'])
                .to_string();
            let probe = text.trim_start();
            if probe.is_empty() {
                head_lines.push(text);
                continue;
            }
            // SSE 的有效帧：`data:` / `event:` / 注释 `:`
            if probe.starts_with("data:") || probe.starts_with("event:") || probe.starts_with(':') {
                is_sse = true;
                head_lines.push(text);
                break;
            }
            // 非 SSE 内容（多半是错误 JSON）→ 再多读几行看看，但别无限读
            head_lines.push(text);
            if head_lines.len() > 8 {
                break;
            }
        }

        if !is_sse {
            // 上游返回的不是 SSE：读完整段，按普通响应回错误
            let mut rest = String::new();
            let _ = reader.read_to_string(&mut rest);
            let _ = child.kill();
            let body = format!("{}{}", head_lines.join("\n"), rest);
            // 上下文窗口溢出：返回 400 + invalid_request_error，
            // 让 Claude Code 触发 auto-compaction 而非盲目重试。
            if is_anthropic && crate::anthropic::is_context_overflow_error(&body) {
                let err = crate::anthropic::AnthropicErrorResponse::bad_request(
                    "prompt is too long: 请压缩对话或缩短输入后重试",
                );
                let _ = client.write_all(&Response::json(400, &err).to_bytes());
                let _ = client.flush();
                return Ok(());
            }
            let e = MnError::Network {
                stage: "上游推理服务".to_string(),
                reason: summarize_body(&body),
            };
            if is_anthropic {
                // Anthropic 客户端只认 Anthropic 错误信封
                let err = crate::anthropic::AnthropicErrorResponse::from_mn(&e);
                let _ = client.write_all(&Response::json(502, &err).to_bytes());
            } else {
                let _ = client.write_all(&Response::error(&e).to_bytes());
            }
            let _ = client.flush();
            return Ok(());
        }

        // ---- 写响应头（chunked，长度未知）----
        client.set_nodelay(true).ok();
        let head = format!(
            "HTTP/1.1 200 OK\r\n\
         Content-Type: text/event-stream; charset=utf-8\r\n\
         Cache-Control: no-cache, no-transform\r\n\
         X-Accel-Buffering: no\r\n\
         Transfer-Encoding: chunked\r\n\
         Server: mangosteen/{}\r\n\
         Connection: close\r\n\r\n",
            mangosteen_core::identity::VERSION
        );
        if client.write_all(head.as_bytes()).is_err() {
            let _ = child.kill();
            return Ok(());
        }
        let _ = client.flush();

        // ---- 逐行转发 ----
        //
        // Anthropic 路径用有状态 translator 把 OpenAI chunk 转成 Anthropic 事件
        // （message_start → content_block_* → message_delta → message_stop）；
        // 其余路径保持原直通（只改 model 字段）。
        let mut translator = if is_anthropic {
            Some(protocol::AnthropicStreamTranslator::new(&target.model_id))
        } else {
            None
        };

        // 把一个上游 SSE 行（含 `data:` 前缀）转换为一组待写出的帧。
        let convert =
            |t: &mut Option<protocol::AnthropicStreamTranslator>, line: &str| -> Vec<String> {
                if let Some(tr) = t {
                    let payload = line
                        .strip_prefix("data:")
                        .map(str::trim_start)
                        .unwrap_or("");
                    if payload.is_empty() {
                        return Vec::new();
                    }
                    if payload == "[DONE]" {
                        // Anthropic 流以 message_stop 结束，绝不外发 [DONE]
                        tr.finish()
                    } else {
                        tr.push(payload)
                    }
                } else {
                    vec![format!(
                        "{}\n",
                        protocol::rewrite_sse_line(line, &target.model_id)
                    )]
                }
            };

        let emit = |c: &mut TcpStream, frames: &[String]| -> bool {
            for f in frames {
                if !write_chunk(c, f.as_bytes()) {
                    return false;
                }
            }
            true
        };

        for l in &head_lines {
            let frames = convert(&mut translator, l);
            if !emit(client, &frames) {
                let _ = child.kill();
                return Ok(());
            }
        }

        loop {
            let mut line = Vec::new();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) => {}
                Err(_) => break, // 超时或被杀
            }
            let text = String::from_utf8_lossy(&line)
                .trim_end_matches(['\r', '\n'])
                .to_string();
            let frames = convert(&mut translator, &text);
            if !emit(client, &frames) {
                // 客户端断开（用户点「停止」/关页面）→ 立刻停上游，
                // 否则引擎会继续把剩下的 token 全部生成完，白烧 CPU
                let _ = child.kill();
                let _ = child.wait();
                return Ok(());
            }
        }

        // 流结束：若 translator 尚未 finish（上游 EOF 但没发 [DONE]），补发结束帧。
        // finish() 幂等：已结束时返回空，不会重复发。
        if let Some(tr) = translator.as_mut() {
            let frames = tr.finish();
            if !frames.is_empty() {
                let _ = emit(client, &frames);
            }
        }

        // ---- 结束 chunked 流 ----
        let _ = client.write_all(b"0\r\n\r\n");
        let _ = client.flush();
        // P1-3：curl 正常退出 → 清零失败计数；非零（上游断流）→ 累计。
        match child.wait() {
            Ok(st) if st.success() => {
                self.upstream_guard
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .on_success();
            }
            _ => {
                self.upstream_guard
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .on_failure();
            }
        }
        Ok(())
    }
}

/// 原始请求体透传前的推理强度归一化（流式路径不解析 ChatRequest，
/// 直接改写 JSON 的 reasoning_effort 字段）。
fn sanitize_reasoning_effort_body(body: Vec<u8>) -> Vec<u8> {
    match serde_json::from_slice::<serde_json::Value>(&body) {
        Ok(mut v) => {
            let mapped = v
                .get("reasoning_effort")
                .and_then(|x| x.as_str())
                .map(crate::protocol::normalize_reasoning_effort);
            if let Some(m) = mapped {
                v["reasoning_effort"] = serde_json::Value::String(m);
            }
            serde_json::to_vec(&v).unwrap_or(body)
        }
        Err(_) => body,
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;
    use crate::http::upstream::write_chunk;
    use std::collections::HashMap;

    fn req(method: &str, path: &str, body: &str) -> ParsedRequest {
        ParsedRequest {
            method: method.to_string(),
            path: path.to_string(),
            query: String::new(),
            headers: HashMap::new(),
            body: body.as_bytes().to_vec(),
        }
    }

    /// 只有 `stream: true` 的推理请求才走直通路径。
    ///
    /// 判定错了后果很严重：非流式请求走流式路径会破坏 `Content-Length`
    /// 语义；流式请求走缓冲路径则退化成「等全部生成完才返回」。
    #[test]
    fn detects_stream_requests() {
        // 正常流式
        assert!(is_stream_request(&req(
            "POST",
            "/v1/chat/completions",
            r#"{"model":"m","stream":true,"messages":[]}"#
        )));
        assert!(is_stream_request(&req(
            "POST",
            "/v1/completions",
            r#"{"model":"m","stream":true}"#
        )));

        // 非流式
        assert!(!is_stream_request(&req(
            "POST",
            "/v1/chat/completions",
            r#"{"model":"m","stream":false,"messages":[]}"#
        )));
        // 缺省 stream → 非流式（协议默认）
        assert!(!is_stream_request(&req(
            "POST",
            "/v1/chat/completions",
            r#"{"model":"m","messages":[]}"#
        )));
        // 非推理路由
        assert!(!is_stream_request(&req(
            "POST",
            "/api/deploy",
            r#"{"stream":true}"#
        )));
        // 非 POST
        assert!(!is_stream_request(&req(
            "GET",
            "/v1/chat/completions",
            "{}"
        )));
        // body 不是 JSON → 不能崩，按非流式处理
        assert!(!is_stream_request(&req(
            "POST",
            "/v1/chat/completions",
            "not json"
        )));
    }

    /// SSE 单行改写：只改 `model`，帧结构必须原样保留。
    #[test]
    fn rewrites_single_sse_line() {
        let line =
            r#"data: {"model":"/abs/path/model.gguf","choices":[{"delta":{"content":"你"}}]}"#;
        let out = protocol::rewrite_sse_line(line, "qwen2.5:q4_k_m");
        assert!(out.starts_with("data: "), "帧前缀必须保留：{out}");
        let payload = out.trim_start_matches("data: ");
        let v: serde_json::Value = serde_json::from_str(payload).expect("仍是合法 JSON");
        assert_eq!(v["model"], "qwen2.5:q4_k_m", "model 必须改写为模型 ID");
        assert_eq!(v["choices"][0]["delta"]["content"], "你", "内容不能丢");

        // [DONE] 与非 data 行原样返回
        assert_eq!(
            protocol::rewrite_sse_line("data: [DONE]", "x"),
            "data: [DONE]"
        );
        assert_eq!(protocol::rewrite_sse_line("", "x"), "");
        assert_eq!(
            protocol::rewrite_sse_line("event: ping", "x"),
            "event: ping"
        );
    }

    /// chunked 帧格式必须严格符合 HTTP/1.1：`<hex len>\r\n<data>\r\n`。
    ///
    /// 格式错一位浏览器就解析失败，症状是「流式完全没有输出」。
    #[test]
    fn chunk_encoding_format_is_correct() {
        // 用一个本地 listener 验证真实写出的字节
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let h = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            write_chunk(&mut s, b"hello")
        });

        let mut client = TcpStream::connect(addr).unwrap();
        assert!(h.join().unwrap(), "写 chunk 应成功");

        let mut got = Vec::new();
        client.read_to_end(&mut got).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&got),
            "5\r\nhello\r\n",
            "chunked 帧格式错误：{got:?}"
        );
    }

    /// 推理强度归一化：OpenAI 标准值映射到上游模板支持集。
    #[test]
    fn sanitize_reasoning_effort_maps_openai_values() {
        let out = sanitize_reasoning_effort_body(
            br#"{"model":"m","messages":[],"reasoning_effort":"high"}"#.to_vec(),
        );
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["reasoning_effort"], "xhigh", "high → xhigh");

        let out2 = sanitize_reasoning_effort_body(br#"{"reasoning_effort":"minimal"}"#.to_vec());
        let v2: serde_json::Value = serde_json::from_slice(&out2).unwrap();
        assert_eq!(v2["reasoning_effort"], "low", "minimal → low");

        // 无该字段 → 不注入
        let out3 = sanitize_reasoning_effort_body(br#"{"model":"m"}"#.to_vec());
        let v3: serde_json::Value = serde_json::from_slice(&out3).unwrap();
        assert!(v3.get("reasoning_effort").is_none(), "无字段不注入");
    }
}
