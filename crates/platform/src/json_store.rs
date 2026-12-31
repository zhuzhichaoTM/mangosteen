//! 通用 JSON 单文件存储。
//!
//! 提取自 `state.rs`（部署台账）与 `session/src/lib.rs`（会话）的
//! 重复模式：「单文件 JSON + atomic_write_private + .bak 备份 + 兜底加载」。
//!
//! ## 使用方式
//!
//! ```ignore
//! struct MyStore { inner: JsonStore<MyFile> }
//!
//! impl MyStore {
//!     pub fn new(path: PathBuf) -> Self {
//!         Self { inner: JsonStore::new(path, "my") }
//!     }
//!     pub fn load(&self) -> MnResult<MyFile> { self.inner.load() }
//!     pub fn save(&self, file: &MyFile) -> MnResult<()> { self.inner.save(file) }
//! }
//! ```

use std::path::{Path, PathBuf};

use crate::error::{MnError, MnResult};
use serde::{de::DeserializeOwned, Serialize};

/// JSON 单文件存储：原子写 + 私有权限 + 可选 .bak 备份。
#[derive(Debug, Clone)]
pub struct JsonStore<T> {
    path: PathBuf,
    /// 日志/错误信息中的领域名（如 "state"、"session"、"models"）
    domain: &'static str,
    /// 是否在写入前备份现有文件到 `.bak`
    backup: bool,
    _phantom: std::marker::PhantomData<T>,
}

impl<T> JsonStore<T>
where
    T: Serialize + DeserializeOwned + Default,
{
    /// 构造：默认不备份、使用 pretty JSON。
    pub fn new(path: PathBuf, domain: &'static str) -> Self {
        Self {
            path,
            domain,
            backup: false,
            _phantom: std::marker::PhantomData,
        }
    }

    /// 构造并启用 `.bak` 备份（适用于台账类关键数据）。
    pub fn with_backup(path: PathBuf, domain: &'static str) -> Self {
        Self {
            path,
            domain,
            backup: true,
            _phantom: std::marker::PhantomData,
        }
    }

    /// 文件路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 读取。文件不存在或为空时返回 `T::default()`。
    pub fn load(&self) -> MnResult<T> {
        match crate::fs::read_to_string_opt(&self.path)? {
            None => Ok(T::default()),
            Some(t) if t.trim().is_empty() => Ok(T::default()),
            Some(t) => serde_json::from_str(&t).map_err(|e| MnError::ConfigIo {
                path: self.path.clone(),
                reason: format!("{} JSON 解析失败：{e}", self.domain),
            }),
        }
    }

    /// 写入（原子替换 + 私有权限）。
    ///
    /// 成功落盘的 `save:` 细节只在 `MANGOSTEEN_DEBUG=1` 时输出：一次部署会
    /// 触发十余次全量状态写入，逐条刷屏会淹没阶段进度；失败始终打印。
    /// `quiet` 参数保留以兼容既有调用点。
    pub fn save(&self, value: &T, quiet: bool) -> MnResult<()> {
        let _ = quiet;
        if self.backup && self.path.is_file() {
            if let Ok(prev) = std::fs::read(&self.path) {
                let bak = self.path.with_extension("json.bak");
                if crate::fs::atomic_write(&bak, &prev).is_ok() {
                    let _ = crate::fs::set_private_permissions(&bak);
                }
            }
        }
        let text = serde_json::to_string_pretty(value)
            .map_err(|e| MnError::config(self.domain, format!("序列化失败：{e}")))?;
        let debug = std::env::var_os("MANGOSTEEN_DEBUG").is_some();
        if debug {
            eprintln!(
                "[{}] save: path={:?} text_len={}",
                self.domain,
                self.path,
                text.len()
            );
        }
        let result = crate::fs::atomic_write_private(&self.path, text.as_bytes());
        match &result {
            Ok(()) => {
                if debug {
                    eprintln!("[{}] save: written OK path={:?}", self.domain, self.path);
                }
            }
            Err(e) => eprintln!(
                "[{}] save: WRITE FAILED path={:?} error={:?}",
                self.domain, self.path, e
            ),
        }
        result.map_err(|e| MnError::config(self.domain, format!("写入失败：{e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
    struct TestFile {
        #[serde(default)]
        items: Vec<String>,
    }

    fn temp_path(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mn-jsonstore-{}-{}-{}",
            tag,
            std::process::id(),
            crate::time::now_unix_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("test.json")
    }

    #[test]
    fn load_missing_returns_default() {
        let p = temp_path("missing");
        let store = JsonStore::<TestFile>::new(p, "test");
        let v = store.load().unwrap();
        assert_eq!(v, TestFile::default());
    }

    #[test]
    fn save_then_load_roundtrip() {
        let p = temp_path("roundtrip");
        let store = JsonStore::<TestFile>::new(p.clone(), "test");
        let f = TestFile {
            items: vec!["a".into(), "b".into()],
        };
        store.save(&f, true).unwrap();
        let loaded = store.load().unwrap();
        assert_eq!(loaded, f);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn backup_creates_bak_file() {
        let p = temp_path("backup");
        let store = JsonStore::<TestFile>::with_backup(p.clone(), "test");
        // 首次写入（无备份）
        store
            .save(
                &TestFile {
                    items: vec!["v1".into()],
                },
                true,
            )
            .unwrap();
        // 第二次写入应生成 .bak
        store
            .save(
                &TestFile {
                    items: vec!["v2".into()],
                },
                true,
            )
            .unwrap();
        let bak = p.with_extension("json.bak");
        assert!(bak.exists(), ".bak 文件应存在");
        let bak_content = std::fs::read_to_string(&bak).unwrap();
        assert!(bak_content.contains("v1"), ".bak 应含旧版本");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn corrupt_json_returns_error() {
        let p = temp_path("corrupt");
        std::fs::write(&p, "{ invalid json").unwrap();
        let store = JsonStore::<TestFile>::new(p.clone(), "test");
        let err = store.load().unwrap_err();
        assert!(err.to_string().contains("JSON 解析失败"));
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }
}
