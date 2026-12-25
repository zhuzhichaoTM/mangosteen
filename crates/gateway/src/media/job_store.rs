//! 媒体生成任务台账（不透明 job_id → 后端上下文）。
//!
//! 提交时把 provider / model / 上游地址与后端外部 id 绑定，查询与下载时
//! 按 job_id 精确还原——修复旧实现 `backend_for_model(None)` 丢模型上下文的隐患。
//! 全局进程级单例：媒体任务跨请求、生命周期独立于单个连接，无需挂到 GatewayServer。

use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use mangosteen_core::{MnError, MnResult};

use super::model::MediaJob;

#[derive(Debug, Clone)]
struct Entry {
    job: MediaJob,
    created: Instant,
}

#[derive(Debug, Default)]
struct Store {
    entries: HashMap<String, Entry>,
}

static STORE: OnceLock<RwLock<Store>> = OnceLock::new();

fn store() -> &'static RwLock<Store> {
    STORE.get_or_init(|| RwLock::new(Store::default()))
}

/// TTL：24 小时。媒体生成完成后结果仍需一段时间可下载。
const JOB_TTL_SECS: u64 = 24 * 3600;

/// 生成不透明 job_id（时间戳 + 单调计数，避免同秒冲突）。
fn next_job_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("job-{ts:016x}-{n:08x}")
}

/// 登记一次提交，返回对外暴露的不透明 job_id。
pub fn register(job: MediaJob) -> String {
    let job_id = next_job_id();
    let mut guard = store().write().unwrap_or_else(|e| e.into_inner());
    guard.entries.insert(
        job_id.clone(),
        Entry {
            job,
            created: Instant::now(),
        },
    );
    job_id
}

/// 按 job_id 精确取回任务上下文（过期条目视为不存在）。
pub fn get(job_id: &str) -> MnResult<MediaJob> {
    let mut guard = store().write().unwrap_or_else(|e| e.into_inner());
    // 顺手清理过期条目（无需后台线程）。
    guard
        .entries
        .retain(|_, e| e.created.elapsed().as_secs() < JOB_TTL_SECS);
    guard
        .entries
        .get(job_id)
        .map(|e| e.job.clone())
        .ok_or_else(|| {
            MnError::bad_request(format!(
                "未知或已过期的媒体任务 `{job_id}`；请重新提交生成请求"
            ))
        })
}

/// 仅测试用：清空台账。
#[cfg(test)]
pub fn clear_for_test() {
    store()
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .entries
        .clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::model::Modality;

    fn job() -> MediaJob {
        MediaJob {
            provider_id: "comfyui".into(),
            external_id: "prompt-123".into(),
            modality: Modality::Video,
            model_id: "minimax-h3".into(),
            base_url: "http://127.0.0.1:8188".into(),
        }
    }

    #[test]
    fn register_then_get_roundtrip() {
        clear_for_test();
        let id = register(job());
        assert!(id.starts_with("job-"));
        let got = get(&id).unwrap();
        assert_eq!(got.external_id, "prompt-123");
        assert_eq!(got.model_id, "minimax-h3");
        assert_eq!(got.base_url, "http://127.0.0.1:8188");
        assert!(get("nonexistent").is_err());
        clear_for_test();
    }
}
