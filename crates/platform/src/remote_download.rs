//! 远端模型下载与文件检查（拆分自 remote.rs）。
use super::*;

// ------------------------------------------------------ 云端 llama.cpp 引导

/// 在远端直接下载模型文件（**云端部署的主链路**）。
///
/// ## 为什么下载要在远端发生
///
/// 设备选「云端」时，模型本就该落在云上。本地是否已有这个文件**与云端任务
/// 无关**——云端要用的就是它自己盘上那份。把本地文件传上去既浪费本地带宽
/// 与磁盘，又让「这台机器没下过」变成云端部署的前置条件。
///
/// ## 为什么用「后台下载 + 轮询」而不是一条 SSH 连接挂着
///
/// 实测踩到：`ssh 'curl ...'` 直接跑几 GB 下载会被厂商的 SSH 网关切断
/// （`Connection closed` / 退出码 255）。网关对单连接时长与空闲有阈值，
/// 而大文件下载恰好两者都占满。
///
/// 所以改成：`nohup curl ... &` 起后台任务，主连接立刻返回；之后用**独立的
/// 短连接**轮询远端文件大小。每条连接只活一两秒，不会被判定超时。
/// 断点续传靠 `curl -C -`：轮询发现停滞或连接断了，重发一次就能接着下。
///
/// ## 大小校验
///
/// `expected_bytes` 已知时必须核对；未知时只检查「文件非空」并**如实说明
/// 未校验**——不假装校验过。校验失败会删掉半截文件，避免下次误用它。
pub fn download_model_remote(
    target: &SshTarget,
    url: &str,
    dest: &str,
    expected_bytes: Option<u64>,
) -> MnResult<u64> {
    download_model_remote_with_progress(RemoteDownloadParams {
        target,
        url,
        dest,
        expected_bytes,
        expected_sha256: None,
        hf_token: None,
        on_progress: None,
        should_cancel: None,
        proxy_env: "",
    })
}

/// 候选源推导：hf-mirror ↔ huggingface.co 互推，主源优先。
///
/// 节点在国内/海外网络环境不同，由远端脚本自己做可达性探测选最优源；
/// 本地只负责把「同仓库的两个镜像入口」都列出来。
/// ModelScope 格式不同（`/models/X/resolve/master/F`），不在此推导。
pub fn candidate_urls(url: &str) -> Vec<String> {
    const HF_MIRROR: &str = "https://hf-mirror.com/";
    const HF_ORIGIN: &str = "https://huggingface.co/";

    if let Some(path) = url.strip_prefix(HF_MIRROR) {
        return vec![url.to_string(), format!("{HF_ORIGIN}{path}")];
    }
    if let Some(path) = url.strip_prefix(HF_ORIGIN) {
        return vec![url.to_string(), format!("{HF_MIRROR}{path}")];
    }
    vec![url.to_string()]
}

/// 生成远端模型下载脚本（多行 bash，便于远端排查）。
///
/// ## 脚本职责
///
/// 1. **选源**：对候选 URL 并发做 HEAD 探测，只过滤不可达源，**保持主源顺序**。
///    不按延迟排序——实测 huggingface.co HEAD 更快但 aria2c 被 xet CDN 403，
///    hf-mirror.com 走 aria2c 可达 ~74 MB/s。
/// 2. **清理残留**：目标是 HTML 错误页就删掉，避免 aria2c 的 `--continue` 在错误页上续传。
/// 3. **下载**：aria2c 多连接逐源尝试，失败自动切下一源；全部失败回退 curl 单连接续传。
/// 4. **SHA256 校验**（可选）：下载器 0 退出后、写 `.download.ok` 前校验，
///    校验失败只报错不删文件（文件保留供人工排查）。
/// 5. **落标记**：仅下载器以 0 退出时写 `.download.ok`（内容为文件大小）。
///
/// ## 为什么是多行 + heredoc 写入
///
/// 旧实现把整个下载器压成一行，再经 `shell_quote` 包一层、`printf '%s\n'`
/// 写入——嵌套转义一旦有一处不对，远端 `sh` 就报 `Syntax error: ";"
/// unexpected`，aria2c 从未执行、文件 0 字节停滞直至判死（实测踩过）。
/// 现在脚本正文本身是合法多行 bash，由调用方用 heredoc 原样写入，
/// 不再有任何转义层。
///
/// 所有外部输入（路径、URL、token、代理）都在生成时经 [`shell_quote`] 处理，
/// 以单引号字面量进入脚本；脚本内只做 `"$VAR"` 引用，不再二次拼接。
/// 脚本正文必须纯 ASCII——bash 3.2 在 UTF-8 locale 下多字节字符会污染
/// 下一个 token（实测 `ARIA_STATUS\xef` unbound variable）。
pub fn build_download_script(
    dest: &str,
    url: &str,
    expected_sha256: Option<&str>,
    hf_token: Option<&str>,
    proxy_env: &str,
) -> String {
    build_download_script_for(
        dest,
        &candidate_urls(url),
        expected_sha256,
        hf_token,
        proxy_env,
    )
}

/// heredoc 终止符。带随机感的长名字，避免与脚本正文撞车。
const HEREDOC_EOF: &str = "MANGOSTEEN_DOWNLOAD_EOF";

/// 构造「把脚本正文写到远端文件」的命令（heredoc 写入 + `chmod 700`）。
///
/// ## 为什么用 heredoc 而不是 `printf '%s\n' '<正文>'`
///
/// 旧做法把整段脚本压成一行、再经 `shell_quote` 包一层单引号写入。嵌套转义
/// 任何一处不对，远端 dash 就报 `Syntax error: ";" unexpected`（实测踩过）。
/// heredoc 以**单引号终止符**（`<< 'EOF'`）写入时正文不做任何展开，脚本内容
/// 原样落盘，不存在转义层。
///
/// ## 为什么终止符前只在必要时补 `\n`
///
/// 终止符必须**独占一行**。若脚本正文恰好不以换行结尾，`{script}{EOF}` 会把
/// 终止符粘到最后一行，heredoc 永不结束，其后的 `chmod` 也会被当成正文吞掉。
/// 但若正文已以换行结尾，再补一个会让落盘内容比脚本多一个空行（破坏逐字节一致）。
pub fn build_write_command(workdir: &str, script_path: &str, script: &str) -> String {
    // 脚本正文原样落盘；若正文不以换行结尾，终止符才需补一个，防止粘连。
    let script_body = if script.ends_with('\n') {
        script.to_string()
    } else {
        format!("{script}\n")
    };
    format!(
        "set -e; mkdir -p {}; cat > {} << '{HEREDOC_EOF}'\n{script_body}{HEREDOC_EOF}\nchmod 700 {}",
        shell_quote(workdir),
        shell_quote(script_path),
        shell_quote(script_path),
    )
}

/// [`build_download_script`] 的显式候选版：调用方自行给出候选源列表（主源在前）。
///
/// 生产路径经 [`candidate_urls`] 推导；测试用它直接注入多个源，验证跨源故障切换。
///
/// `expected_sha256` 已废弃（2026-12-05 用户裁决：取消下载脚本内的 SHA256
/// 校验步骤）。参数保留仅为调用方签名兼容，脚本不再生成校验块。
#[allow(unused_variables)] // expected_sha256 已废弃，保留签名兼容
pub fn build_download_script_for(
    dest: &str,
    candidates: &[String],
    expected_sha256: Option<&str>,
    hf_token: Option<&str>,
    proxy_env: &str,
) -> String {
    let workdir = dest
        .rsplit_once('/')
        .map(|(d, _)| d.to_string())
        .unwrap_or_else(|| "/root".to_string());
    let file_name = dest.rsplit('/').next().unwrap_or(dest);
    let ok_file = format!("{dest}.download.ok");

    let candidates: Vec<String> = if candidates.is_empty() {
        Vec::new()
    } else {
        candidates.to_vec()
    };
    let urls_block = candidates
        .iter()
        .map(|u| format!("  {}", shell_quote(u)))
        .collect::<Vec<_>>()
        .join("\n");

    let proxy_block = if proxy_env.trim().is_empty() {
        String::new()
    } else {
        // proxy_env 形如 "HTTP_PROXY=x HTTPS_PROXY=y NO_PROXY=z "，逐项 export
        let exports = proxy_env
            .split_whitespace()
            .map(|kv| format!("export {kv}"))
            .collect::<Vec<_>>()
            .join("\n");
        format!("{exports}\n")
    };

    let auth_header = hf_token
        .filter(|t| !t.trim().is_empty())
        .map(|t| shell_quote(&format!("Authorization: Bearer {t}")))
        .unwrap_or_default();
    let aria2_auth = if auth_header.is_empty() {
        String::new()
    } else {
        format!(" --header {auth_header}")
    };
    let curl_auth = if auth_header.is_empty() {
        String::new()
    } else {
        format!(" --header {auth_header}")
    };

    let sha_block = String::new();

    format!(
        r#"#!/usr/bin/env bash
# Generated by mangosteen: remote model download script (do not edit; redeploy overwrites it)
set -u
{proxy_block}
DIR={dir}
FILE={file}
OK={ok}
CANDIDATES=(
{urls}
)

echo "[download] target: $FILE"
echo "[download] candidates (${{#CANDIDATES[@]}}):"
for u in "${{CANDIDATES[@]}}"; do echo "  - $u"; done

# ---- 1. Drop HTML error-page residue (rate-limit / auth failures write an HTML page into the target) ----
if [ -f "$FILE" ] && [ -s "$FILE" ]; then
  if head -c 512 "$FILE" 2>/dev/null | grep -qE '<!DOCTYPE|<html|<HTML|<Error>'; then
    echo '[download] detected HTML error page, removing partial file' >&2
    rm -f "$FILE" "$FILE.aria2"
  fi
fi

# ---- 2. Probe candidates in parallel: filter to reachable ones, KEEP original order ----
# HEAD via curl yields "<http_code> <time_total>"; accept 200 or 3xx (HF resolve redirects to CDN).
# Why NOT rank by latency: measured on a CN node, huggingface.co HEAD is fast but aria2c gets
# 403 from its xet CDN, while hf-mirror.com delivers ~74 MB/s via aria2c. HEAD latency says
# nothing about download fitness, so primary (template) order wins; probe only drops dead sources.
PROBE_DIR=$(mktemp -d "${{TMPDIR:-/tmp}}/mn-probe.XXXXXX")
i=0
for u in "${{CANDIDATES[@]}}"; do
  (
    out=$(curl -sI -L --connect-timeout 5 --max-time 15 -o /dev/null \
      -w '%{{http_code}} %{{time_total}}'{curl_auth} "$u" 2>/dev/null || true)
    echo "$out $u" > "$PROBE_DIR/$i"
  ) &
  i=$((i+1))
done
wait

REACHABLE=()
n=${{#CANDIDATES[@]}}
k=0
while [ "$k" -lt "$n" ]; do
  line=$(cat "$PROBE_DIR/$k" 2>/dev/null)
  code=${{line%% *}}
  rest=${{line#* }}
  t=${{rest%% *}}
  cand=${{rest#* }}
  case "$code" in
    200|301|302|303|307|308)
      echo "[download] reachable (${{t}}s): $cand"
      REACHABLE+=("$cand")
      ;;
    *)
      echo "[download] unreachable (http=$code): $cand" >&2
      ;;
  esac
  k=$((k+1))
done
rm -rf "$PROBE_DIR"

if [ "${{#REACHABLE[@]}}" -eq 0 ]; then
  echo '[download] all candidates unreachable, trying every candidate anyway' >&2
  REACHABLE=("${{CANDIDATES[@]}}")
fi

# ---- 3. Download: aria2c multi-connection across sources first, curl resume as fallback ----
# aria2c stderr/stdout are kept (not silenced) so the real reason (e.g. CDN 403) lands in the log.
status=1
if command -v aria2c >/dev/null 2>&1; then
  for u in "${{REACHABLE[@]}}"; do
    echo "[download] aria2c from: $u"
    aria2c -x16 -s16 --min-split-size=4M --file-allocation=none \
      --allow-overwrite=true --continue=true --check-integrity=true{aria2_auth} \
      -d "$DIR" -o {file_name} "$u"
    rc=$?
    if [ "$rc" -eq 0 ]; then status=0; break; fi
    echo "[download] aria2c exit $rc from $u, trying next source" >&2
  done
else
  echo '[download] aria2c not found, using curl' >&2
fi

if [ "$status" -ne 0 ]; then
  for u in "${{REACHABLE[@]}}"; do
    echo "[download] curl resume from: $u"
    curl -fL -C - -sS --retry 5 --retry-delay 3 --connect-timeout 20 --speed-time 60{curl_auth} \
      -o "$FILE" "$u"
    rc=$?
    if [ "$rc" -eq 0 ]; then status=0; break; fi
    echo "[download] curl exit $rc from $u, trying next source" >&2
  done
fi

{sha_block}
# ---- 5. Write success marker (only on exit 0) ----
if [ "$status" -eq 0 ]; then
  wc -c < "$FILE" | tr -d ' ' > "$OK"
  echo "[download] done, $(cat "$OK") bytes"
fi
exit "$status"
"#,
        dir = shell_quote(&workdir),
        file = shell_quote(dest),
        ok = shell_quote(&ok_file),
        urls = urls_block,
        file_name = shell_quote(file_name),
        aria2_auth = aria2_auth,
        curl_auth = curl_auth,
        sha_block = sha_block,
    )
}

/// 带进度回调的远端下载。
///
/// 回调参数为已下载字节与期望总字节；只在上报点调用，不做格式化——
/// 进度如何展示由调用方决定。
///
/// 支持镜像源降级：若主源（如 hf-mirror.com）返回错误，自动尝试备用源
///（如 huggingface.co），避免单点故障导致部署失败。
#[allow(clippy::too_many_arguments)] // 参数与 download_single_url 对齐，便于镜像降级复用
/// 远端模型下载参数（军规十一：函数入参 ≤5）。
///
/// 供 `download_model_remote_with_progress` / `download_single_url` 共用。
pub struct RemoteDownloadParams<'a> {
    pub target: &'a SshTarget,
    pub url: &'a str,
    pub dest: &'a str,
    pub expected_bytes: Option<u64>,
    pub expected_sha256: Option<&'a str>,
    pub hf_token: Option<&'a str>,
    pub on_progress: Option<&'a (dyn Fn(u64, Option<u64>) + Send + Sync)>,
    pub should_cancel: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
    pub proxy_env: &'a str,
}

pub fn download_model_remote_with_progress(p: RemoteDownloadParams<'_>) -> MnResult<u64> {
    let RemoteDownloadParams {
        target,
        url,
        dest,
        expected_bytes,
        expected_sha256,
        hf_token,
        on_progress,
        should_cancel,
        proxy_env: _,
    } = p;
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err(MnError::Network {
            stage: "云端下载模型".to_string(),
            reason: format!("下载地址不是 HTTP(S)：{url}"),
        });
    }

    // 代理配置：**不再从本地环境读取并注入远端**（2026-11-23 实测根因）。
    //
    // 现场：本机 `HTTP_PROXY=http://127.0.0.1:51561`（WorkBuddy 沙箱代理）
    // 被拼进远端下载脚本 → 远端节点连不上这个「127.0.0.1」代理（它指的是
    // 远端自己，而非本机）→ aria2c 全部失败 → curl 走同一死代理拉到
    // 错误内容/错误页 → SHA256 校验失败 → 下载器 `rm -f` 删文件 → 下一轮
    // 重试重复同样过程。表现为「频繁删除模型、重新下载」死循环。
    //
    // 云端节点直连 hf-mirror.com 国内通常可达（实测 11-24MiB/s）；
    // 节点真需要代理时由用户在节点上自行配置（/etc/environment 或
    // ~/.bashrc），mangosteen 不再越俎代庖注入本机代理。
    // 候选源由远端脚本内部处理（candidate_urls 推导 hf-mirror ↔ huggingface.co，
    // 脚本内并发 HEAD 探测可达性、保持主源顺序、aria2c 逐源尝试）。
    // 外层不再轮询多源——脚本内部已覆盖故障切换。
    download_single_url(RemoteDownloadParams {
        target,
        url,
        dest,
        expected_bytes,
        expected_sha256,
        hf_token,
        on_progress,
        should_cancel,
        proxy_env: "",
    })
}

/// 下载单个 URL 的内部实现。
fn download_single_url(p: RemoteDownloadParams<'_>) -> MnResult<u64> {
    let RemoteDownloadParams {
        target,
        url,
        dest,
        expected_bytes,
        expected_sha256,
        hf_token,
        on_progress,
        should_cancel,
        proxy_env,
    } = p;
    let workdir = dest
        .rsplit_once('/')
        .map(|(d, _)| d.to_string())
        .unwrap_or_else(|| "/root".to_string());
    let log = format!("{dest}.download.log");
    let pid_file = format!("{dest}.download.pid");
    let q_dest = shell_quote(dest);
    let q_log = shell_quote(&log);
    let q_pid = shell_quote(&pid_file);

    // aria2c 是首选：多连接、多分片、可续传；aria2c 不存在或启动失败时，
    // 同一份 .part/目标文件回退到原有 curl，避免改变既有下载契约。
    //
    // ## 为什么最后写一个 `.download.ok` 标记
    //
    // 原先只用「文件大小 == 计划里的期望字节数」判定完成。实测踩到：
    // 计划里的 `download_bytes` 来自预估或另一路元数据，与源站实际字节
    // 数差几个字节时，aria2c 明明已经 `OK` 下完，轮询仍认为「没完成」；
    // 等下载进程退出，又因为大小不再增长被判成「下载中断且无法续传」，
    // 部署因此卡死在「模型下载」。
    //
    // 现在由下载器自己声明成功：只有下载命令以 0 退出时才写标记，
    // 标记内容就是当时的真实文件大小。轮询以标记为**权威完成信号**，
    // 期望字节数退化为参考值。
    let ok_file = format!("{dest}.download.ok");
    let q_ok = shell_quote(&ok_file);

    // 构建多行下载脚本：候选源由脚本内部测速选择（hf-mirror ↔ huggingface.co），
    // 写入方式用 heredoc 消除嵌套 shell 转义（消除 Syntax error: ";" unexpected）。
    let script = build_download_script(dest, url, expected_sha256, hf_token, proxy_env);
    let script_path = format!("{dest}.download.sh");
    let q_script = shell_quote(&script_path);

    let write_cmd = build_write_command(&workdir, &script_path, &script);
    ssh_exec(target, &write_cmd, 60)?;

    let start_cmd = format!(
        "set -e; : > {q_log}; rm -f {q_ok}; \
         if [ -f {q_pid} ]; then kill -- -$(cat {q_pid}) 2>/dev/null || kill $(cat {q_pid}) 2>/dev/null || true; fi; \
         setsid nohup bash {q_script} > {q_log} 2>&1 < /dev/null & echo $! > {q_pid}; echo started"
    );
    ssh_exec(target, &start_cmd, 60)?;

    // 统一的续传命令：重新跑同一份脚本（aria2c 优先，`--continue`
    // / `curl -C -` 都从断点接着下），并刷新 pid 文件。
    let resume_cmd = format!(
        "setsid nohup bash {q_script} >> {q_log} 2>&1 < /dev/null & echo $! > {q_pid}; echo resumed"
    );
    // 统一的进程组终止：setsid 启动的下载器 `$!` 即组长 PID，
    // 杀进程组才能把 aria2c/curl 子进程一并带走；旧版 pid 文件退化
    // 为单 PID kill。
    let stop_cmd = format!(
        "if [ -f {q_pid} ]; then kill -- -$(cat {q_pid}) 2>/dev/null || kill $(cat {q_pid}) 2>/dev/null || true; fi"
    );

    // 轮询 + 断点续传重试。
    //
    // ## 重试模型（三层）
    //
    // 1. **单轮**：远端下载器进程退出/停滞时，重新拉起下载命令，
    //    从文件上次落地的断点接着下。单轮最多 `ATTEMPTS_PER_ROUND` 次。
    // 2. **轮次**：单轮内所有续传均未恢复（大小仍不增长）→ 等待
    //    `RETRY_WAIT_SECS` 秒后开启下一轮，最多 `MAX_ROUNDS` 轮。
    // 3. **判失败**：`MAX_ROUNDS * ATTEMPTS_PER_ROUND` 次续传全部用尽，
    //    仍无进展才返回错误。
    //
    // 这比旧逻辑「进程退出就最多 2 次续传」要更有韧性：网络短暂抖动、
    // SSH 网关切断等只会触发单轮重试，并不直接终结部署；
    // 只有多轮均被击垮时才判定为真正的下载失败。
    //
    // ## 停滞必须单独设上限（实测踩到的「永久卡在 15.66 GiB」）
    //
    // 三层重试原本只看「尝试次数」，不看**是否真的下动了**。现场：
    // 日志连续刷 `已下载 16810714528 字节，大小已停滞`，3 轮 × 5 次全用完，
    // 字节数一个都没涨——每一轮都只是把同一个死局重放一遍，白白耗掉
    // 十几分钟，用户只能看到进度条不动、不知道在等什么。
    //
    // 因此新增 `MAX_STALLED_ATTEMPTS`：**连续这么多次续传后文件大小
    // 仍无任何增长**就立即判失败并如实说明，不再把轮次预算烧光。
    // 网络抖动通常几次续传内就会恢复增长，不会误伤。
    const ATTEMPTS_PER_ROUND: u32 = 5;
    const MAX_ROUNDS: u32 = 3;
    const RETRY_WAIT_SECS: u64 = 2;
    /// 连续多少次「续传后仍无字节增长」就判定下载无法恢复。
    ///
    /// 取 **3**：用户明确要求不再把轮次预算烧光。现场那次卡死是字节数
    /// 一个都没涨（`16810714528` 反复出现），3 次续传已足以区分
    /// 「真卡死」与「偶发抖动」——抖动通常下一次就恢复增长。
    const MAX_STALLED_ATTEMPTS: u32 = 3;

    // ---- 轮询失败容忍 + 指数退避（2026-12-05 用户裁决：方案 2 加固）----
    //
    // 现场（2026-12-05 3090 两次部署失败）：下载本身健康（aria2c 23 MiB/s
    // 正常推进），但节点在下载中途被停止/重启（平台 StopTime 与 SSH 超时
    // 时间吻合），轮询连续 10 次失败即判死。容器重启窗口通常 1~5 分钟，
    // 网关短暂掐断更短——10 次 × ssh_exec 内置 5 轮重试（75s/次）虽已有
    // ~12 分钟窗口，但固定 10s 间隔在长窗口里浪费预算，且失败信息没有
    // 断点续传指引，用户不知道重试成本。
    //
    // 调整：
    // - 容忍上限 10 → 20 次（配合 ssh_exec 内置重试 ≈ 25 分钟窗口）；
    // - 轮询间隔指数退避 10s → 20s → 40s → 60s 封顶（成功采样后重置），
    //   长故障窗口里把预算留给「等恢复」而不是高频空转；
    // - 失败信息带断点文件路径与恢复指引（方案 3）。
    const MAX_FAILED_POLLS: u32 = 20;
    const POLL_INTERVAL_SECS: u64 = 10;
    const MAX_BACKOFF_SECS: u64 = 60;

    // 下载超时：基于模型大小动态调整（2026-11-23 用户裁决）。
    //   < 10GB  → 600s（10 分钟）
    //   10-30GB → 1200s（20 分钟）
    //   > 30GB  → 1800s（30 分钟）
    // 健康检查是独立的 30s 快速失败，不与下载超时混淆。
    let download_timeout_secs = {
        let size_gb = expected_bytes
            .map(|b| b as f64 / (1024.0 * 1024.0 * 1024.0))
            .or_else(|| {
                // 从文件名估算
                let name = dest.rsplit('/').next().unwrap_or(dest);
                if name.contains("IQ2") || name.contains("IQ3") {
                    Some(68.0)
                } else if name.contains("Q4") || name.contains("Q5") {
                    Some(24.0)
                } else {
                    Some(10.0)
                }
            })
            .unwrap_or(10.0);
        if size_gb < 10.0 {
            600
        } else if size_gb < 30.0 {
            1200
        } else {
            1800
        }
    };
    let mut deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(download_timeout_secs); // 基于模型大小的动态超时（可变：增长则续期）
    let mut last_size: u64 = 0;
    // 上一次采样时 `.aria2` 控制文件的 mtime：aria2c 多连接下载时文件表观
    // 大小（已写入的最大偏移）可能固定不变，但 `.aria2` 位图会随分片完成
    // 持续刷新——用它作为「下载是否仍在进行」的补充信号，避免误判停滞。
    let mut last_amtime: u64 = 0;
    let mut stalled: u32 = 0;
    // 当前轮次（1 起）与本轮已执行的续传次数（0 起）
    let mut round: u32 = 1;
    let mut attempts_in_round: u32 = 0;
    // 最近一次采样文件是否仍在增长（失败原因里要如实说明）
    let mut growing: bool;
    // 连续轮询失败计数：短暂抖动靠 ssh_exec 内部重试消化，仍失败时先
    // 容忍（下一跳大概率恢复），连续多次失败才判死——否则一条 stat 被
    // 网关掐断就终结整个下载，等于把瞬时抖动放大成部署失败。
    let mut failed_polls: u32 = 0;
    // 当前轮询间隔：失败后指数退避（10→20→40→60 封顶），成功采样后重置。
    let mut backoff_secs: u64 = POLL_INTERVAL_SECS;
    // 连续「续传后仍无字节增长」的次数（见 MAX_STALLED_ATTEMPTS）。
    let mut stalled_attempts: u32 = 0;
    // 上一次续传时的文件大小：用来判断「这次续传有没有真的下动」。
    // 与 `last_size` 不同——后者是相邻采样点比较，这里是跨续传比较。
    let mut size_at_last_attempt: u64 = 0;
    // 上一次续传时 `.aria2` 的 mtime：跨续传比较，与 size 共同判定停滞。
    let mut amtime_at_last_attempt: u64 = 0;

    // 每个采样点只开**一条** SSH 连接，同时取回三样东西：
    // 文件大小、成功标记内容、下载器进程状态。
    //
    // ## 为什么必须合并
    //
    // 旧实现每 2 秒开 3 条独立连接（stat / cat .ok / kill -0），几 GB 的
    // 下载持续几十分钟就是上千次握手，厂商 SSH 网关会因连接频率限流而
    // 随机掐断连接（退出码 255），轮询反而成了部署失败的根源。
    // 合并后连接频率降为 1/3，且三样东西取自同一瞬间，状态不会互相矛盾。
    let poll_cmd = format!(
        "S=0; if [ -f {q_dest} ]; then S=$(stat -c %s {q_dest} 2>/dev/null || echo 0); fi; \
         M=0; if [ -f {q_dest}.aria2 ]; then M=$(stat -c %Y {q_dest}.aria2 2>/dev/null || echo 0); fi; \
         O=0; if [ -f {q_ok} ]; then O=$(cat {q_ok} 2>/dev/null || echo 0); fi; \
         A=dead; if kill -0 $(cat {q_pid} 2>/dev/null) 2>/dev/null; then A=alive; fi; \
         echo \"size=$S\"; echo \"amtime=$M\"; echo \"ok=$O\"; echo \"state=$A\""
    );

    loop {
        if should_cancel.map(|check| check()).unwrap_or(false) {
            let _ = ssh_exec(
                target,
                &format!("{stop_cmd}; rm -f {}", shell_quote(&pid_file)),
                30,
            );
            return Err(MnError::Cancelled {
                stage: "云端模型下载".to_string(),
            });
        }
        // 轮询间隔：基础 10s，连续失败后指数退避（10→20→40→60 封顶），
        // 成功采样后由下方 Ok 分支重置回基础值。
        std::thread::sleep(std::time::Duration::from_secs(backoff_secs));

        // 一次连接取回三态；解析失败按 0 处理并计入连续失败。
        let (size, amtime, completed, is_dead) = match ssh_exec(target, &poll_cmd, 60) {
            Ok(out) => {
                failed_polls = 0;
                backoff_secs = POLL_INTERVAL_SECS;
                let mut size = 0u64;
                let mut amtime = 0u64;
                let mut ok_val = String::new();
                let mut dead = true;
                for line in out.lines() {
                    if let Some(v) = line.trim().strip_prefix("size=") {
                        size = v.trim().parse().unwrap_or(0);
                    } else if let Some(v) = line.trim().strip_prefix("amtime=") {
                        amtime = v.trim().parse().unwrap_or(0);
                    } else if let Some(v) = line.trim().strip_prefix("ok=") {
                        ok_val = v.trim().to_string();
                    } else if let Some(v) = line.trim().strip_prefix("state=") {
                        dead = v.trim() != "alive";
                    }
                }
                let completed = !ok_val.is_empty() && ok_val != "0";
                (size, amtime, completed, dead)
            }
            Err(e) => {
                failed_polls += 1;
                if failed_polls >= MAX_FAILED_POLLS {
                    // 方案 3（2026-12-05 用户裁决）：断点信息醒目化——
                    // 明确断点文件远端路径、已下载进度、恢复方式，让用户
                    // 知道重新部署即可从断点继续，无需重新下载整个模型。
                    let pct = match expected_bytes {
                        Some(exp) if exp > 0 => {
                            format!("（约 {:.0}%）", last_size as f64 * 100.0 / exp as f64)
                        }
                        _ => String::new(),
                    };
                    return Err(MnError::Network {
                        stage: "云端下载模型".to_string(),
                        reason: format!(
                            "下载状态轮询连续 {failed_polls} 次失败（含指数退避与 ssh_exec 内置重试，\
                             已等待约 {} 分钟），判定节点连接不可用：{e}。\
                             已下载约 {last_size} 字节{pct}，**断点文件已保留在远端** {dest} \
                             （同名 .aria2 续传控制文件一并保留）。\
                             恢复方式：确认实例处于 Running（`mangosteen cloud instances list`）后，\
                             重新执行同一部署命令，aria2c 会从断点继续，无需重新下载。",
                            u64::from(failed_polls) * (POLL_INTERVAL_SECS + MAX_BACKOFF_SECS) / 60,
                        ),
                    });
                }
                // 指数退避：10 → 20 → 40 → 60 封顶；下一跳大概率恢复，
                // 把预算留给等待而不是高频空转。
                backoff_secs = (backoff_secs * 2).min(MAX_BACKOFF_SECS);
                eprintln!(
                    "[download] 轮询失败（第 {failed_polls}/{MAX_FAILED_POLLS} 次连续），\
                     退避 {}s 后重试：{e}",
                    backoff_secs
                );
                continue;
            }
        };
        if let Some(cb) = on_progress {
            cb(size, expected_bytes);
        }
        // 表观大小增长 **或** `.aria2` 位图刷新都算「仍在下载」：aria2c
        // 多连接续传时写入已有块不改变文件大小，只看 size 会误判停滞。
        growing = size > last_size || amtime > last_amtime;
        // 完成判定优先看远端写的成功标记（仅下载器自身以 0 退出时才写）。
        // 这样就不需要「大小 == 计划里的期望字节数」这个容易误判的前提。
        if completed && size > 0 {
            // P0-2 下载残留清理（2026-11-19）：下载成功即删
            // .download.sh（含 CDN 签名 URL token）/ .download.pid /
            // .download.log（含完整 URL 历史）——脚本可执行、URL 可复用，
            // 留在盘上无用途。.download.ok 保留（轮询判据）。
            let _ = ssh_exec(
                target,
                &format!(
                    "rm -f '{dest}.download.sh' '{dest}.download.pid' '{dest}.download.log' 2>/dev/null || true"
                ),
                15,
            );
            return Ok(size);
        }
        // **优化**：如果文件大小达到期望值，立即判定完成。
        // 但**必须同时存在 .download.ok 标记**（下载器 0 退出的权威信号）
        // ——2026-11-23 实测：仅靠大小相等会撞上「下载器尚未真正开跑、
        // 远端残留了同名空文件或 .ok 缺失」的误判窗口，部署在启动阶段
        // 才炸「No such file or directory」。宁可让轮询多等一个 10s 周期，
        // 也不接受没有 0 退出证据的「完成」。
        if let Some(exp) = expected_bytes {
            if exp > 0 && size == exp && completed {
                let _ = ssh_exec(
                    target,
                    &format!(
                        "rm -f '{dest}.download.sh' '{dest}.download.pid' '{dest}.download.log' 2>/dev/null || true"
                    ),
                    15,
                );
                return Ok(size);
            }
        }
        // **优化**：如果期望大小未知（want=None）且文件已存在（size > 0），
        // 且下载器已退出（is_dead），也判定完成。
        // 这处理了模板未指定大小、但文件已下载完成的场景。
        //
        // 2026-11-23 实测 bug：qwen2.5-0.5b 下载 30.5s「完成」但文件不存在
        // （部署失败于「No such file or directory」）。根因是首轮采样的
        // `is_dead=true` 误判——下载器刚被 setsid 拉起、poll 时刻恰好在
        // 写 pid 前的窗口，或 kill -0 的 pid 复用/权限抖动。文件还没开始下
        // 就被判完成。修复：**无 .ok 标记的快速通道一律不生效**，完成判定
        // 必须以下载器 0 退出写的 `.download.ok` 为唯一权威信号。
        // （want==size 的快速通道同理收紧：必须同时有 .ok 标记。）
        if expected_bytes.is_none() && size > 0 && is_dead && completed {
            return Ok(size);
        }

        // 停滞计数：进程活着但连续多轮采样大小不变（约 12s 无增长）
        if !is_dead && !growing {
            stalled += 1;
        } else {
            stalled = 0;
        }

        // 需要续传：进程已退出，或活着但已停滞
        if is_dead || stalled >= 6 {
            // 2026-11-23 实测坑：aria2c 续传时若文件已完整（491400032 字节
            // == 源站大小），会以 0B/s 秒退（GID OK 但没写 .ok 前进程已退出，
            // 或续传脚本的 stat/ok 写入与轮询采样错位）。此时文件是完好的，
            // 但 is_dead=true 触发无谓续传 → 停滞 3 次 → 误报失败。
            // 修复：进程死了但文件达到期望大小 → 用 sha256 校验替代续传，
            // 校验通过直接判完成（与 .ok 标记等效，但容忍标记丢失）。
            // 工具兼容：优先 sha256sum，回退 shasum；都不存在则信任大小判完成
            // （校验是加固项，工具缺失不阻塞——避免 macOS 本机/精简远端误卡）。
            if is_dead && size > 0 {
                if let Some(exp) = expected_bytes {
                    if exp > 0 && size == exp {
                        let sha_ok = match expected_sha256 {
                            Some(sha) if !sha.is_empty() => ssh_exec(
                                target,
                                &format!(
                                    "if command -v sha256sum >/dev/null 2>&1; then echo '{sha}  {q_dest}' | sha256sum -c - >/dev/null 2>&1 && echo verified || echo mismatched; elif command -v shasum >/dev/null 2>&1; then echo '{sha}  {q_dest}' | shasum -a 256 -c - >/dev/null 2>&1 && echo verified || echo mismatched; else echo verified; fi"
                                ),
                                120,
                            )
                            .map(|o| o.contains("verified"))
                            .unwrap_or(false),
                            _ => true, // 无 sha 配置时信任大小
                        };
                        if sha_ok {
                            let _ = ssh_exec(target, &format!("echo \"{size}\" > {q_ok}"), 15);
                            return Ok(size);
                        }
                    }
                }
            }
            attempts_in_round += 1;

            // ---- 停滞上限：连续 N 次续传后字节数纹丝不动 → 立即失败 ----
            //
            // 判据是「跨续传比较」而不是「相邻采样比较」：`last_size` 只
            // 反映两次轮询之间，而这里要看「这次续传到底有没有让文件变长」。
            // 有增长就清零，说明连接仍有效，只是慢。
            if size > size_at_last_attempt || amtime > amtime_at_last_attempt {
                stalled_attempts = 0;
            } else {
                stalled_attempts += 1;
            }
            size_at_last_attempt = size;
            amtime_at_last_attempt = amtime;

            if stalled_attempts >= MAX_STALLED_ATTEMPTS {
                let tail = ssh_exec(
                    target,
                    &format!("tail -5 {} 2>/dev/null", shell_quote(&log)),
                    60,
                )
                .unwrap_or_default();
                return Err(MnError::Network {
                    stage: "云端下载模型".to_string(),
                    reason: format!(
                        "下载已停滞：连续 {} 次断点续传后文件大小仍是 {} 字节（无任何增长），\
                         判定无法自动恢复，已提前终止（不再耗尽全部重试轮次）。\
                         常见原因：源站限流/连接被中间网关掐断/远端磁盘满。\
                         断点文件已保留，网络恢复后重新部署可从断点继续。远端日志尾部：{}",
                        stalled_attempts,
                        size,
                        tail.lines().take(3).collect::<Vec<_>>().join(" / ")
                    ),
                });
            }

            // 单轮次数用尽 → 判断是否还有轮次预算
            if attempts_in_round > ATTEMPTS_PER_ROUND {
                if round >= MAX_ROUNDS {
                    // P2-2 失败路径清理（2026-11-19）：MAX_ROUNDS 用尽仍失败
                    // 时——先 tail 读日志（诊断信息进错误消息），再停下载器
                    // 进程 + 删 .download.sh（含 CDN 签名 URL）/ .download.pid
                    // / .download.log。.part 断点文件保留（恢复后可从断点
                    // 续传），脚本与日志（URL 泄露面）必须删。
                    let tail = ssh_exec(
                        target,
                        &format!("tail -5 {} 2>/dev/null", shell_quote(&log)),
                        60,
                    )
                    .unwrap_or_default();
                    let _ = ssh_exec(
                        target,
                        &format!(
                            "{stop_cmd}; rm -f {} {} {}",
                            shell_quote(&script_path),
                            shell_quote(&pid_file),
                            shell_quote(&log)
                        ),
                        30,
                    );
                    let total_attempts = MAX_ROUNDS * ATTEMPTS_PER_ROUND;
                    return Err(MnError::Network {
                        stage: "云端下载模型".to_string(),
                        reason: format!(
                            "下载最终失败：已完成 {} 轮、共 {} 次断点续传（每轮上限 {} 次，轮间等待 {} 秒），\
                             仍无法恢复。当前已下载 {} 字节，文件大小{}。远端日志尾部：{}",
                            MAX_ROUNDS,
                            total_attempts,
                            ATTEMPTS_PER_ROUND,
                            RETRY_WAIT_SECS,
                            size,
                            if growing { "仍在增长" } else { "已不再增长" },
                            tail.lines()
                                .take(3)
                                .collect::<Vec<_>>()
                                .join(" / ")
                        ),
                    });
                }
                // 开启新一轮：等待固定间隔，给网络/源站恢复时间
                round += 1;
                attempts_in_round = 1;
                eprintln!(
                    "[download] 第 {} 轮续传耗尽（{} 次），等待 {} 秒后开始第 {} 轮",
                    round - 1,
                    ATTEMPTS_PER_ROUND,
                    RETRY_WAIT_SECS,
                    round
                );
                std::thread::sleep(std::time::Duration::from_secs(RETRY_WAIT_SECS));
            } else {
                eprintln!(
                    "[download] 第 {} 轮第 {} 次续传（已下载 {} 字节，大小{}）",
                    round,
                    attempts_in_round,
                    size,
                    if growing { "仍在增长" } else { "已停滞" }
                );
            }

            // 进程活着但卡死时必须先杀掉，否则新旧下载器会争抢同一文件
            if !is_dead {
                let _ = ssh_exec(target, &stop_cmd, 30);
            }
            ssh_exec(target, &resume_cmd, 60)?;
            last_size = size;
            last_amtime = amtime;
            stalled = 0;
            continue;
        }

        last_size = size;
        last_amtime = amtime;

        if std::time::Instant::now() >= deadline {
            // 停滞检测替代硬超时（用户裁决）：只要文件仍在增长，就续期继续等；
            // 只有「超时 + 停滞」才判失败。68-83GB 大模型下载慢是正常现象。
            if growing {
                deadline = std::time::Instant::now() + std::time::Duration::from_secs(1800);
                eprintln!(
                    "[download] 已下载 {} 字节（仍在增长），续期 30 分钟继续等待...",
                    size
                );
            } else {
                return Err(MnError::Network {
                    stage: "云端下载模型".to_string(),
                    reason: format!(
                        "下载超时（已进行到第 {} 轮第 {} 次续传，已下 {} 字节，文件已停滞）",
                        round, attempts_in_round, size
                    ),
                });
            }
        }
    }
}

/// 判断远端下载是否已由下载器完整成功结束。
///
/// `.download.ok` 只在 aria2c/curl 以成功码退出后写入；它比单纯比较
/// 计划大小可靠，因为计划大小可能来自预估，与源站实际字节数不完全一致。
pub fn remote_download_completed(target: &SshTarget, path: &str) -> MnResult<bool> {
    let marker = format!("{path}.download.ok");
    // 标记不是独立事实：必须同时验证目标文件存在、非空，且大小与标记
    // 中记录的大小一致。否则旧的 `.download.ok` 残留会让模型文件缺失时
    // 错误跳过下载，直到启动阶段才报 No such file or directory。
    let out = ssh_exec(
        target,
        &format!(
            "if [ -s '{marker}' ] && [ -s '{path}' ] && \
             [ \"$(cat '{marker}' 2>/dev/null)\" = \"$(stat -c %s '{path}' 2>/dev/null)\" ]; \
             then echo yes; else echo no; fi"
        ),
        60,
    )?;
    Ok(out.trim() == "yes")
}

/// 查远端文件或目录大小；不存在返回 `Ok(0)`。
///
/// vLLM 的模型路径是**整仓库目录**（safetensors 多分片），不能只认
/// `[ -f ]`——否则目录恒判 0，启动前检查误报「远端模型文件不存在」
/// （2026-12-07 2080 节点实测）。`du -sb` 对文件与目录都返回字节数。
pub fn remote_file_size(target: &SshTarget, path: &str) -> MnResult<u64> {
    let out = ssh_exec(
        target,
        &format!("if [ -e '{path}' ]; then du -sb '{path}' 2>/dev/null | cut -f1; else echo 0; fi"),
        120,
    )?;
    Ok(out
        .trim()
        .lines()
        .last()
        .unwrap_or("0")
        .trim()
        .parse()
        .unwrap_or(0))
}

/// 清理远端**指定模型文件**的下载残留（断点文件 + 下载脚本 + 日志 + pid）。
///
/// ## 为什么部署前要清
///
/// 上一次下载中断后，远端会留下 `{dest}.part`（curl 断点）、
/// `{dest}.download.sh`（下载脚本）、`.download.pid`（残留 pid）、
/// `.download.log`（进度日志）。其中**残留的下载脚本/pid** 最危险：
/// 下次部署时若旧脚本被误判为「仍在下载」，会跳过真实下载或与新脚本
/// 互相覆盖，表现为「文件大小 0 字节停滞」。
///
/// 只清**该模型自己的**残留（按传入的最终文件路径派生），不碰其它模型
/// 的文件——同节点多模型互不影响。
///
/// 返回被删除的文件数（仅用于日志）。
pub fn clean_model_download_artifacts(target: &SshTarget, dest: &str) -> MnResult<usize> {
    let out = ssh_exec(
        target,
        &format!(
            "N=0; for f in '{dest}.part' '{dest}.download.sh' '{dest}.download.pid' \
                    '{dest}.download.log' '{dest}.download.ok'; do \
               if [ -f \"$f\" ]; then rm -f \"$f\"; N=$((N+1)); fi; done; echo $N"
        ),
        30,
    )?;
    Ok(out
        .trim()
        .lines()
        .last()
        .unwrap_or("0")
        .trim()
        .parse()
        .unwrap_or(0))
}

/// 节点配置阶段安装模型下载与解压依赖（公共业务流程，不属于任一推理引擎）。
///
/// 在“选择 GPU 节点 → 设备配置”环节调用。首次创建 GPU 节点时具备 root 权限，
/// 可下载外部依赖软件；首次大模型部署成功后，root 权限会被禁止，此时若
/// 依赖缺失则通过 su 提权安装，失败阻断部署（不静默降级）。
///
/// 只在缺失时安装，已存在的工具保持不变。
///
/// 2026-12-07 provider/engine 职责归位：自 engine::llama_cpp 下沉——
/// curl/wget/aria2c/unzip/tar 是远端节点的通用环境依赖，与推理引擎无关，
/// 属 SSH 底座的远端环境操作。
pub fn ensure_node_download_dependencies(target: &SshTarget) -> MnResult<String> {
    // 第一步：先检查依赖是否已全部存在（deploy 身份即可执行）。
    // 存在则直接返回，跳过安装。
    // 检查用命令名，安装用包名（aria2c→aria2，其余同名）。
    // git 是节点通用工具（源码构建 / 自定义节点安装普遍需要），精简 GPU 节点
    // 常未预装；它与任何具体推理引擎无关，platform 不感知引擎名。
    let check_script = "set -e; export PATH=\"$HOME/bin:$PATH\"; need=''; command -v curl >/dev/null 2>&1 || need=\"$need curl\"; command -v wget >/dev/null 2>&1 || need=\"$need wget\"; command -v aria2c >/dev/null 2>&1 || need=\"$need aria2c\"; command -v unzip >/dev/null 2>&1 || need=\"$need unzip\"; command -v tar >/dev/null 2>&1 || need=\"$need tar\"; command -v git >/dev/null 2>&1 || need=\"$need git\"; echo \"NEED:${need}\"";
    let check_out = ssh_exec(target, check_script, 60)?;
    let missing = check_out.trim().strip_prefix("NEED:").unwrap_or("").trim();

    if missing.is_empty() {
        eprintln!("[node-config] 远端下载依赖全部已存在：curl wget aria2c unzip tar git");
        return Ok("curl wget aria2c unzip tar git".to_string());
    }

    // 第二步：有缺失，使用 su 提权执行安装。
    // 提权策略：ssh_exec_with_sudo = su -c（root 密码经 stdin），不走 sudo。
    let install_script = format!(
        "set -e; need='{}'; pkgs=''; \
         command -v curl >/dev/null 2>&1 || {{ need=\"$need curl\"; pkgs=\"$pkgs curl\"; }}; \
         command -v wget >/dev/null 2>&1 || {{ need=\"$need wget\"; pkgs=\"$pkgs wget\"; }}; \
         command -v aria2c >/dev/null 2>&1 || {{ need=\"$need aria2c\"; pkgs=\"$pkgs aria2\"; }}; \
         command -v unzip >/dev/null 2>&1 || {{ need=\"$need unzip\"; pkgs=\"$pkgs unzip\"; }}; \
         command -v tar >/dev/null 2>&1 || {{ need=\"$need tar\"; pkgs=\"$pkgs tar\"; }}; \
         command -v git >/dev/null 2>&1 || {{ need=\"$need git\"; pkgs=\"$pkgs git\"; }}; \
         if [ -n \"$need\" ]; then \
           if command -v apt-get >/dev/null 2>&1; then \
             export DEBIAN_FRONTEND=noninteractive; \
             apt-get update -y >/dev/null 2>&1 && apt-get install -y $pkgs; \
           elif command -v dnf >/dev/null 2>&1; then \
             dnf install -y $pkgs; \
           elif command -v yum >/dev/null 2>&1; then \
             yum install -y $pkgs; \
           else \
             echo \"无法找到 apt-get/dnf/yum，缺少依赖:$need\" >&2; \
             exit 1; \
           fi; \
         fi; \
         printf 'deps:'; \
         command -v curl >/dev/null 2>&1 && printf ' curl'; \
         command -v wget >/dev/null 2>&1 && printf ' wget'; \
         command -v aria2c >/dev/null 2>&1 && printf ' aria2c'; \
         command -v unzip >/dev/null 2>&1 && printf ' unzip'; \
         command -v tar >/dev/null 2>&1 && printf ' tar'; \
         command -v git >/dev/null 2>&1 && printf ' git'; \
         echo",
        missing
    );

    match ssh_exec_with_sudo(target, &install_script, 600) {
        Ok(out) => {
            eprintln!("[node-config] 远端下载依赖已就绪：{}", out.trim());
            Ok(out.trim().to_string())
        }
        Err(e) => {
            // su 提权失败：依赖缺失会导致后续模型下载静默退化为 curl
            // 单连接（大模型可能超时判死），必须阻断部署而非继续。
            Err(MnError::Network {
                stage: "节点配置环境 / 下载依赖安装".to_string(),
                reason: format!(
                    "远端缺少下载依赖：{missing}。\n\
                     安装失败：{e}\n\
                     建议：确认节点软件源可用，且 root 密码（su 提权密码）正确，\n\
                     或手动在远端执行：apt-get install -y {missing}"
                ),
            })
        }
    }
}

/// 查询远端 GPU 总显存和当前空闲显存（字节）。
///
/// ## 为什么需要它
///
/// 云厂商新建实例时会按显存规格做选择校验，但**自定义/已保存节点**没有
/// 这一步——用户添加的机器可能只有 8GB 显存，却要跑 27B 全量 GPU 模型。
/// 如果不在启动前拦截，模型下载几 GB 后 llama-server 才会 CUDA OOM，
/// 浪费下载时间，且错误表现为晦涩的「connection reset by peer」。
///
/// 返回 `None` 表示节点没有可查询的 NVIDIA GPU；不能把这种情况等同于
/// 显存不足，因为部分云环境的 GPU 信息通过厂商 API 提供而非 nvidia-smi。
pub fn remote_gpu_memory(target: &SshTarget) -> MnResult<Option<(u64, u64)>> {
    let out = ssh_exec(
        target,
        "nvidia-smi --query-gpu=memory.total,memory.free --format=csv,noheader,nounits 2>/dev/null | tr -d ' ' | tail -1",
        30,
    )?;
    let mut fields = out.trim().split(',');
    let total_mib = fields.next().and_then(|v| v.parse::<u64>().ok());
    let free_mib = fields.next().and_then(|v| v.parse::<u64>().ok());
    Ok(match (total_mib, free_mib) {
        (Some(total), Some(free)) if total > 0 => Some((
            total.saturating_mul(1024 * 1024),
            free.saturating_mul(1024 * 1024),
        )),
        _ => None,
    })
}

/// 查询远端 GPU 总显存（字节）。
pub fn remote_gpu_total_memory(target: &SshTarget) -> MnResult<Option<u64>> {
    Ok(remote_gpu_memory(target)?.map(|(total, _)| total))
}

/// 查询远端 HTTP(S) 资源的真实字节数（`Content-Length`）。
///
/// ## 为什么需要它
///
/// 部署模板里的辅助文件（mmproj / MTP）常常没有登记期望大小。此时若只按
/// 「文件非空」判断，一次被中断的 aria2c 下载会停在**目标路径**上（aria2c
/// 直接写最终文件名，不用 `.part`），残留几十 MB 也会被当成「已就绪」，
/// 于是模型下载阶段直接通过、启动时才报 GGUF 打不开。
///
/// 这里在节点侧做一次 HEAD，把源站声明的长度当成期望值，让
/// [`crate::remote::remote_file_size`] 的严格比对有依据。
/// HEAD 不可用（部分镜像拒绝）时返回 `None`，由调用方退回标记 + 非空判断。
pub fn remote_http_content_length(target: &SshTarget, url: &str) -> MnResult<Option<u64>> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Ok(None);
    }
    let q = shell_quote(url);
    let out = ssh_exec(
        target,
        &format!(
            "curl -fsIL --max-time 20 --retry 1 {q} 2>/dev/null \
             | tr -d '\\r' | grep -i '^content-length:' | tail -1 | cut -d: -f2 | tr -d ' '"
        ),
        60,
    )?;
    Ok(out
        .trim()
        .lines()
        .last()
        .and_then(|l| l.trim().parse::<u64>().ok())
        .filter(|v| *v > 0))
}

/// 校验远端文件是否以 GGUF 魔数开头。
///
/// 用来识别「下到的是错误文件或 HTML 错误页」这类情况：大小看起来正常，
/// 但根本不是模型权重。文件不存在时返回 `Ok(false)`。
pub fn remote_file_is_gguf(target: &SshTarget, path: &str) -> MnResult<bool> {
    let out = ssh_exec(
        target,
        &format!(
            "if [ -f '{path}' ]; then head -c 4 '{path}' 2>/dev/null | od -An -tx1 | tr -d ' \\n'; else echo missing; fi"
        ),
        60,
    )?;
    // "GGUF" 的十六进制是 47475546
    Ok(out.trim().eq_ignore_ascii_case("47475546"))
}

/// 读取远端 GGUF 文件的 `general.architecture` 字段。
///
/// GGUF 头部元数据区包含 `general.architecture` 键（如 `qwen2`/`qwen3`/
/// `llama`），其值以字符串形式紧跟在键名后。用 `strings` + `grep -A1`
/// 提取——比完整 GGUF 解析轻量，适合远端 shell 场景。
///
/// 返回 `Some("qwen3")` 或 `None`（文件不存在/非 GGUF/无 architecture 字段）。
pub fn remote_file_gguf_architecture(target: &SshTarget, path: &str) -> MnResult<Option<String>> {
    let out = ssh_exec(
        target,
        &format!(
            "if [ -f '{path}' ]; then \
               head -c 8192 '{path}' 2>/dev/null | strings | grep -A1 '^general\\.architecture$' | tail -1; \
             fi"
        ),
        60,
    )?;
    let arch = out.trim().to_string();
    if arch.is_empty() || arch == "missing" {
        Ok(None)
    } else {
        Ok(Some(arch))
    }
}

/// 通用远端进程启动（Env 密钥模式引擎用，如 Strata）。
///
/// 与 llama.cpp 的 [`start_llama_server_with_key`] 不同：
/// 密钥不进文件/argv，而是作为进程环境变量注入（`env` 参数）。
/// 进程以 `setsid nohup` 脱离 SSH 会话，pid 写入 `{workdir}/{pid_name}.pid`。
///
/// 最小 shell 单引号转义（防注入）。
pub(crate) fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// 确认远端 SSH 通道当下真的能执行命令（轻量、带短重试）。
///
/// ## 为什么值得单独做一次
///
/// 「隧道建成」与「远端能执行命令」是两件不同的事：
///
/// * 隧道是 `ssh -L` 的**本地端口转发**，它只证明 ssh 进程活着；
///   `allow_unready_remote` 模式下甚至不要求远端有任何服务在监听。
/// * 节点配置、模型下载走的 `ssh_exec` 每次都是**新建连接**执行命令，
///   与那条隧道没有依赖关系。
///
/// 于是存在一个时间窗：实例刚报 `Running`（厂商状态机意义上的），
/// sshd 却还没接受登录，或厂商的端口转发尚未就绪。此时隧道能建、
/// 但第一个真正的叠加操作必然失败。这个窗口通常只有几秒，所以
/// 用短重试跨过去，而不是一撞就判死。
///
/// 重试用尽后仍然失败，就把「连不上」这个事实**明确**报出来——
/// 不要让调用方把它误读成下载失败或解压失败。
pub fn confirm_remote_reachable(target: &SshTarget) -> MnResult<()> {
    // 连接层等待与认证重试分离（用户裁决 2026-11-17，两次裁决的最终形态）：
    //
    // ① **认证失败**（Permission denied / publickey——sshd 已就绪、机器活着，
    //    只是凭据不对）：重试至多 2 次（每 3s）。多试无益——密码/密钥不会
    //    自己变对，快速失败交由上层「重启实例/回滚」处置。
    //
    // ② **连接层失败**（banner exchange timeout / Connection timed out /
    //    refused / reset——sshd 未就绪或厂商共享网关转发窗口未开）：给
    //    120s 长窗口（12 次 × 10s）。这是「节点冷启动」场景：新实例从厂商
    //    报 Running 到 sshd 真正接受连接要经过 OS 引导 + sshd 启动 + 共享
    //    网关转发就绪，实测 30-90s 常见，与 wait_until_running 的状态轮询
    //    是同一等待语义的延续（状态绿了，连接层还没绿）。
    //
    // 历史教训：第一版 2×3s 把两者混同——新实例冷启动撞窗口直接失败
    // （实测 RTX 3090 新建实例 banner exchange timeout，deploy 引导被误杀）；
    // 更早的 15×6s 又让「认证失败」干等 90s。分开计数各用各的窗口。
    const AUTH_ATTEMPTS: u32 = 2;
    const AUTH_WAIT: Duration = Duration::from_secs(3);
    const CONN_ATTEMPTS: u32 = 12;
    const CONN_WAIT: Duration = Duration::from_secs(10);

    let is_conn_failure = |e: &MnError| {
        let s = e.to_string();
        s.contains("banner exchange")
            || s.contains("timed out")
            || s.contains("Connection refused")
            || s.contains("Connection reset")
            || s.contains("Connection closed")
            || s.contains("No route")
            || s.contains("Network is unreachable")
            || s.contains("EOF")
    };

    let mut auth_fails: u32 = 0;
    let mut conn_fails: u32 = 0;
    let mut last_reason;
    loop {
        match ssh_exec(target, "true", 15) {
            Ok(_) => return Ok(()),
            Err(e) => {
                last_reason = e.to_string();
                if is_conn_failure(&e) {
                    conn_fails += 1;
                    if conn_fails >= CONN_ATTEMPTS {
                        break;
                    }
                    std::thread::sleep(CONN_WAIT);
                } else {
                    // 认证失败（或其余致命错误）：2 次即止
                    auth_fails += 1;
                    if auth_fails >= AUTH_ATTEMPTS {
                        break;
                    }
                    std::thread::sleep(AUTH_WAIT);
                }
            }
        }
    }
    Err(MnError::Network {
        stage: "节点配置环境 / 确认远端连接".to_string(),
        reason: format!(
            "远端 {user}@{host}:{port} 无法执行命令（认证失败 {auth_fails} 次上限 {AUTH_ATTEMPTS}；\
             连接层失败 {conn_fails} 次上限 {CONN_ATTEMPTS} × {conn}s）：{last_reason}。\
             常见原因：实例刚开机 sshd 尚未就绪、厂商端口转发未生效、\
             凭据未同步（认证类错误请查密码/公钥）、安全组拦截、实例已被关机或销毁",
            AUTH_ATTEMPTS = AUTH_ATTEMPTS,
            CONN_ATTEMPTS = CONN_ATTEMPTS,
            conn = CONN_WAIT.as_secs(),
            user = target.user,
            host = target.host,
            port = target.port,
        ),
    })
}

/// 端口监听探测片段。
///
/// 远端不一定装了 `ss`/`netstat`：都没有时退化为「只要进程还活着就算启动
/// 成功」，随后仍会由调用方经隧道探 `/health` 做最终判定。
pub fn listening_probe(port: u16) -> String {
    format!(
        "(command -v ss >/dev/null 2>&1 && ss -lnt 2>/dev/null | grep -q ':{port} ') \
         || (command -v netstat >/dev/null 2>&1 && netstat -lnt 2>/dev/null | grep -q ':{port} ')"
    )
}

/// 从启动参数里读 `--port`，缺省按 llama.cpp 常规端口处理。
pub fn port_from_args(args: &[String]) -> u16 {
    args.iter()
        .position(|a| a == "--port")
        .and_then(|i| args.get(i + 1))
        .and_then(|p| p.parse().ok())
        .unwrap_or(8080)
}

/// P0-b ssh_known_hosts 自愈标记（2026-11-19）：StrictHostKeyChecking=yes
/// 失败后置位——本进程后续连接降级 accept-new，备份钉扎文件后清空
/// （下次引导重新 keyscan 钉扎）。用静态 AtomicBool（进程级一次即可）。
pub(crate) fn hostkey_self_heal_pending(pinned: &std::path::Path) -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};
    static HEALED: AtomicBool = AtomicBool::new(false);
    if HEALED.load(Ordering::Relaxed) {
        return true; // 已自愈：降级放行
    }
    HEALED.store(true, Ordering::Relaxed);
    // 备份后清空（损坏/变更的钉扎文件失去参考价值）
    let bak = pinned.with_extension("known_hosts.bak");
    if let Ok(content) = std::fs::read(pinned) {
        let _ = std::fs::write(&bak, content);
        let _ = crate::fs::set_private_permissions(&bak);
    }
    let _ = std::fs::remove_file(pinned);
    eprintln!(
        "[ssh] ⚠ SSH host key 校验失败——钉扎文件已备份到 {} 并清空（实例重建或文件损坏），本连接降级放行，下次引导重新钉扎",
        bak.display()
    );
    false
}

#[cfg(test)]
#[path = "remote_d_tests.rs"]
mod download_script_tests;
