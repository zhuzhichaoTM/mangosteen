//! 开放引擎标识与引擎自述元数据目录（军规二 · 零散弹扩展）。
//!
//! ## 为什么存在
//!
//! 旧实现把引擎的**全部形态元数据**（展示名 / 能力表 / 模型格式 / 二进制名）
//! 硬编码在 `config.rs` 的 `InferenceEngine` 枚举 `match` 里。每接入一种推理
//! 引擎，都要在 core / gateway / provider / cli 多处补分支——这正是军规二
//! 禁止的「散弹式修改」。
//!
//! 现在把真相源反转：**引擎自己在 `mangosteen-engine` 里声明
//! [`EngineDescriptor`]，启动时注册进本目录**；上层只按 [`EngineId`] 查询，
//! 不再认识任何枚举变体。新增引擎 = 引擎模块新增一个 descriptor + 注册一行，
//! 框架代码（core / gateway / provider / cli）零改动。
//!
//! ## 依赖方向
//!
//! 本模块在 core（provider 只能依赖 core，不能依赖 engine）。元数据由 engine
//! crate 通过 [`install`] 注入；查询方（provider / orchestration / gateway / cli）
//! 统一读本目录。为避免「未初始化就查询」拿到空值，engine 的公共门面在查询前
//! 会先调用 `mangosteen_engine::init_catalog()` 完成注册。

use std::collections::{BTreeMap, HashSet};
use std::sync::{Mutex, OnceLock, RwLock};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::config::{ApiKeyMode, EngineCapabilities};

/// 开放引擎标识。
///
/// 与旧枚举的关键区别：这是**开放集合**——任何引擎都能用
/// [`EngineId::new`] 声明自己的标识，不需要修改 core 的类型定义。
/// 内部存 `&'static str` 以保持 `Copy`（调用方大量按值传递 ID）；运行期
/// 字符串经进程级 interner 固化，同一标识只泄漏一次。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EngineId(&'static str);

/// 进程级字符串驻留池：把反序列化得到的 `String` 固化为 `&'static str`。
/// 引擎标识数量极少（个位数），驻留开销可忽略。
static INTERNER: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();

impl EngineId {
    /// 从编译期字面量构造（零开销，引擎模块声明 descriptor 时用）。
    pub const fn from_static(id: &'static str) -> Self {
        Self(id)
    }

    /// 从运行期字符串构造（配置反序列化 / HTTP 入参）。
    pub fn new(id: impl AsRef<str>) -> Self {
        let s = id.as_ref().trim();
        let pool = INTERNER.get_or_init(|| Mutex::new(HashSet::new()));
        let mut guard = pool.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&found) = guard.get(s) {
            return Self(found);
        }
        let leaked: &'static str = Box::leak(s.to_string().into_boxed_str());
        guard.insert(leaked);
        Self(leaked)
    }

    /// 稳定标识（配置值 / 部署请求里的推理名称）。
    pub const fn as_str(self) -> &'static str {
        self.0
    }

    /// 同 [`Self::as_str`]，保留旧 `id()` 调用点的语义。
    pub const fn id(self) -> &'static str {
        self.0
    }

    // 已知引擎的便利常量——仅为**兼容**既有调用点，不是穷举注册表。
    // 新增引擎无需在此添加常量：直接用 `EngineId::new("my_engine")` 即可。
    #[allow(non_upper_case_globals)]
    pub const LlamaCpp: Self = Self::from_static("llama_cpp");
    #[allow(non_upper_case_globals)]
    pub const Ollama: Self = Self::from_static("ollama");
    #[allow(non_upper_case_globals)]
    pub const Strata: Self = Self::from_static("strata");
    #[allow(non_upper_case_globals)]
    pub const Vllm: Self = Self::from_static("vllm");
    #[allow(non_upper_case_globals)]
    pub const Sglang: Self = Self::from_static("sglang");
    #[allow(non_upper_case_globals)]
    pub const TensorrtLlm: Self = Self::from_static("tensorrt_llm");
    #[allow(non_upper_case_globals)]
    pub const ComfyUI: Self = Self::from_static("comfyui");

    /// 展示名（从目录查，未注册时回退到标识本身）。
    pub fn display_name(self) -> &'static str {
        crate::engine_catalog::get(self)
            .map(|d| d.display_name)
            .unwrap_or(self.0)
    }

    /// 该引擎推荐的模型格式（从目录查，未注册时给出保守默认）。
    pub fn recommended_format(self) -> &'static str {
        crate::engine_catalog::get(self)
            .map(|d| d.model_format)
            .unwrap_or("gguf")
    }

    /// 可执行文件名（从目录查，未注册时回退到标识本身）。
    pub fn binary_name(self) -> &'static str {
        crate::engine_catalog::get(self)
            .map(|d| d.binary_name)
            .unwrap_or(self.0)
    }

    /// 引擎能力表（从目录查，未注册时给出保守默认）。
    pub fn capabilities(self) -> EngineCapabilities {
        crate::engine_catalog::get(self)
            .map(|d| d.capabilities)
            .unwrap_or(EngineCapabilities::conservative_default())
    }

    /// 声明支持（从目录查；未注册的引擎视为不支持）。
    pub fn is_supported(self) -> bool {
        crate::engine_catalog::get(self).is_some_and(|d| d.supported)
    }

    /// 是否复用外部常驻服务（从目录查）。
    pub fn reuses_external_service(self) -> bool {
        crate::engine_catalog::get(self).is_some_and(|d| d.reuses_external_service)
    }

    /// 从字符串解析（按目录里的 id 与别名匹配；开放集合，未知标识也能构造，
    /// 由上层按「是否注册插件」决定是否可用）。
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        let id = Self::new(s);
        // 目录已注册：按 id / alias 归一化后返回规范 id。
        if let Some(d) = crate::engine_catalog::get(id) {
            return Some(d.id);
        }
        for d in crate::engine_catalog::all() {
            if d.aliases.iter().any(|a| a.eq_ignore_ascii_case(s)) {
                return Some(d.id);
            }
        }
        // 目录未初始化时，仍保留旧引擎别名的解析能力（兼容启动早期查询）。
        match s.to_ascii_lowercase().as_str() {
            "llama_cpp" | "llamacpp" | "llama.cpp" => Some(Self::LlamaCpp),
            "ollama" => Some(Self::Ollama),
            "strata" => Some(Self::Strata),
            "vllm" => Some(Self::Vllm),
            "sglang" => Some(Self::Sglang),
            "tensorrt_llm" | "tensorrt" | "trt" => Some(Self::TensorrtLlm),
            "comfyui" | "comfy_ui" => Some(Self::ComfyUI),
            _ => None,
        }
    }

    /// 全部已注册引擎（UI 下拉 / 设置页真相源）。
    pub fn all() -> Vec<Self> {
        crate::engine_catalog::all().iter().map(|d| d.id).collect()
    }

    /// 是否为 core 侧静态声明的已登记插件引擎。
    /// 兼容旧调用：真相源仍是 engine 注册表，core 只按 descriptor 声明回答。
    pub fn is_registered(self) -> bool {
        crate::engine_catalog::get(self).is_some_and(|d| d.registered)
    }
}

impl Default for EngineId {
    fn default() -> Self {
        Self::LlamaCpp
    }
}

impl std::fmt::Display for EngineId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl From<&'static str> for EngineId {
    fn from(s: &'static str) -> Self {
        Self::from_static(s)
    }
}

impl From<String> for EngineId {
    fn from(s: String) -> Self {
        Self::new(s)
    }
}

impl AsRef<str> for EngineId {
    fn as_ref(&self) -> &str {
        self.0
    }
}

impl Serialize for EngineId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.0)
    }
}

impl<'de> Deserialize<'de> for EngineId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        // 配置值走 parse：既有别名兼容，也能接受目录里注册的新引擎标识。
        Ok(Self::new(raw))
    }
}

/// 引擎自述元数据。每个推理引擎在自己的模块声明一份 `pub static DESCRIPTOR`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineDescriptor {
    /// 稳定标识（配置 / API 值）。
    pub id: EngineId,
    /// 展示名。
    pub display_name: &'static str,
    /// 兼容别名（大小写不敏感）。
    pub aliases: &'static [&'static str],
    /// 该引擎声明支持（未实现的引擎不注册 descriptor）。
    pub supported: bool,
    /// 有对应插件实现（真相源仍是 engine 注册表，此字段供 core 快速判断）。
    pub registered: bool,
    /// 是否复用外部常驻服务（如 Ollama）。
    pub reuses_external_service: bool,
    /// 推荐的模型格式（gguf / safetensors …）。
    pub model_format: &'static str,
    /// 二进制名（doctor 探测用）。
    pub binary_name: &'static str,
    /// 引擎形态能力（探活 / 端口 / TLS / 密钥方式 …）。
    pub capabilities: EngineCapabilities,
    /// 媒体生成 provider id（如 `comfyui`）；None = 非媒体生成引擎。
    /// 网关据此把 `/v1/videos|images` 路由到对应 provider，框架不认识具体引擎。
    pub media_provider: Option<&'static str>,
    /// 该引擎在远端节点需要的通用基础设施（如 `git`）；由 platform 通用 API 安装。
    pub node_dependencies: &'static [&'static str],
    /// 引擎二进制安装地址的来源策略（配置驱动，core 不认识具体引擎）。
    pub install_source: InstallSource,
}

/// 引擎安装地址来源。core 只按此策略取配置值，不写引擎名分支。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallSource {
    /// 不提供（节点/镜像预装）。
    None,
    /// 取 `CloudConfig.llama_server_url`，老 GPU 回落统一常量。
    LlamaServerWithLegacyGpu,
    /// 取 `CloudConfig.strata_install_url`，空值回落官方脚本。
    StrataInstall,
}

/// 兼容引导表（**冻结，不随新引擎增长**）。
///
/// 存在的唯一理由：`mangosteen-provider` 只依赖 core，在某些早期查询路径
/// （如 SSH 引导判断 TLS）还没走到 engine 初始化就要读能力。这份表原样搬迁
/// 自旧的 `InferenceEngine::capabilities()` match，保证行为零变化。
/// engine crate 启动后用自己的 descriptor **覆盖**这些条目——真相源始终是
/// 引擎自述。新增引擎一律只写 engine descriptor，禁止往这里加条目。
#[rustfmt::skip]
const LEGACY_BOOTSTRAP: &[&EngineDescriptor] = &[
    &EngineDescriptor { id: EngineId::LlamaCpp, display_name: "llama.cpp", aliases: &["llamacpp", "llama.cpp"], supported: true, registered: true, reuses_external_service: false, model_format: "gguf", binary_name: "llama-server", capabilities: EngineCapabilities { health_path: "/v1/models", default_port: 8080, fixed_port: None, default_image_id: None, supports_tls: true, api_key_mode: ApiKeyMode::File, model_path_flags: &["--model", "-m", "--mmproj", "--model-draft"], pid_name: "llama-server", supports_model_path: true }, media_provider: None, node_dependencies: &[], install_source: InstallSource::LlamaServerWithLegacyGpu },
    &EngineDescriptor { id: EngineId::Ollama, display_name: "Ollama", aliases: &[], supported: true, registered: false, reuses_external_service: true, model_format: "gguf", binary_name: "ollama", capabilities: EngineCapabilities { health_path: "/", default_port: 11434, fixed_port: None, default_image_id: None, supports_tls: false, api_key_mode: ApiKeyMode::None, model_path_flags: &[], pid_name: "ollama", supports_model_path: false }, media_provider: None, node_dependencies: &[], install_source: InstallSource::None },
    &EngineDescriptor { id: EngineId::Strata, display_name: "Strata", aliases: &[], supported: true, registered: true, reuses_external_service: false, model_format: "gguf", binary_name: "strata", capabilities: EngineCapabilities { health_path: "/v1/models", default_port: 8080, fixed_port: None, default_image_id: None, supports_tls: false, api_key_mode: ApiKeyMode::Env, model_path_flags: &["--model"], pid_name: "strata", supports_model_path: false }, media_provider: None, node_dependencies: &[], install_source: InstallSource::StrataInstall },
    &EngineDescriptor { id: EngineId::Vllm, display_name: "vLLM", aliases: &[], supported: true, registered: true, reuses_external_service: false, model_format: "safetensors", binary_name: "vllm", capabilities: EngineCapabilities { health_path: "/health", default_port: 8000, fixed_port: None, default_image_id: Some("compshareImage-1t4y5aeosple"), supports_tls: false, api_key_mode: ApiKeyMode::File, model_path_flags: &["--model"], pid_name: "vllm", supports_model_path: true }, media_provider: None, node_dependencies: &[], install_source: InstallSource::None },
    &EngineDescriptor { id: EngineId::Sglang, display_name: "SGLang", aliases: &[], supported: false, registered: false, reuses_external_service: false, model_format: "safetensors", binary_name: "sglang", capabilities: EngineCapabilities { health_path: "/health", default_port: 30000, fixed_port: None, default_image_id: None, supports_tls: true, api_key_mode: ApiKeyMode::File, model_path_flags: &["--model-path"], pid_name: "sglang", supports_model_path: true }, media_provider: None, node_dependencies: &[], install_source: InstallSource::None },
    &EngineDescriptor { id: EngineId::TensorrtLlm, display_name: "TensorRT-LLM", aliases: &["tensorrt", "trt"], supported: false, registered: false, reuses_external_service: false, model_format: "safetensors", binary_name: "trtllm-serve", capabilities: EngineCapabilities { health_path: "/health", default_port: 8000, fixed_port: None, default_image_id: None, supports_tls: true, api_key_mode: ApiKeyMode::File, model_path_flags: &["--model"], pid_name: "trtllm-serve", supports_model_path: true }, media_provider: None, node_dependencies: &[], install_source: InstallSource::None },
    &EngineDescriptor { id: EngineId::ComfyUI, display_name: "ComfyUI", aliases: &["comfy_ui"], supported: true, registered: true, reuses_external_service: false, model_format: "safetensors", binary_name: "python", capabilities: EngineCapabilities { health_path: "/system_stats", default_port: 8188, fixed_port: Some(8188), default_image_id: None, supports_tls: false, api_key_mode: ApiKeyMode::None, model_path_flags: &[], pid_name: "python", supports_model_path: false }, media_provider: Some("comfyui"), node_dependencies: &["git"], install_source: InstallSource::None },
];

/// 全局引擎目录：id → descriptor。启动时先装入冻结的兼容引导表，
/// 再由 engine crate 用自述 descriptor 覆盖。
static CATALOG: OnceLock<RwLock<BTreeMap<EngineId, &'static EngineDescriptor>>> = OnceLock::new();

fn catalog() -> &'static RwLock<BTreeMap<EngineId, &'static EngineDescriptor>> {
    CATALOG.get_or_init(|| {
        let mut map = BTreeMap::new();
        for &d in LEGACY_BOOTSTRAP {
            map.insert(d.id, d);
        }
        RwLock::new(map)
    })
}

/// 由 engine crate 在启动时安装全部内置引擎 descriptor。
/// 语义：**覆盖**同 id 条目——引擎自述才是真相源，兼容引导表只是早期兜底。
pub fn install(descriptors: &'static [&'static EngineDescriptor]) {
    let mut map = catalog().write().unwrap_or_else(|e| e.into_inner());
    for d in descriptors {
        map.insert(d.id, d);
    }
}

/// 安装单个 descriptor（测试 / 动态引擎用）。
pub fn install_one(descriptor: &'static EngineDescriptor) {
    let mut map = catalog().write().unwrap_or_else(|e| e.into_inner());
    map.insert(descriptor.id, descriptor);
}

/// 按 id 查询 descriptor。
pub fn get(id: EngineId) -> Option<&'static EngineDescriptor> {
    catalog()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
        .copied()
}

/// 全部已注册 descriptor（按 id 排序，稳定输出）。
pub fn all() -> Vec<&'static EngineDescriptor> {
    let guard = catalog().read().unwrap_or_else(|e| e.into_inner());
    guard.values().copied().collect()
}

/// 是否有任何引擎 descriptor 已注册（供 engine 门面判断是否需要初始化）。
pub fn is_installed() -> bool {
    !catalog()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .is_empty()
}

/// 清空目录（仅测试用，保证测试间隔离）。
#[cfg(test)]
pub fn clear_for_test() {
    catalog().write().unwrap_or_else(|e| e.into_inner()).clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `clear_for_test()` 操作进程级全局 catalog，两个用例并行执行会互相清空，
    /// 导致 `display_name` 随机回落为裸 id（偶发 flaky），用互斥锁串行化。
    static TEST_CATALOG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    static TEST_ENGINE: EngineDescriptor = EngineDescriptor {
        id: EngineId::from_static("test_engine"),
        display_name: "Test Engine",
        aliases: &["te"],
        supported: true,
        registered: true,
        reuses_external_service: false,
        model_format: "gguf",
        binary_name: "test-bin",
        capabilities: EngineCapabilities::conservative_default(),
        media_provider: None,
        node_dependencies: &[],
        install_source: InstallSource::None,
    };

    #[test]
    fn descriptor_drives_all_metadata() {
        let _guard = TEST_CATALOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_for_test();
        install_one(&TEST_ENGINE);
        let id = EngineId::new("test_engine");
        assert_eq!(id.display_name(), "Test Engine");
        assert_eq!(id.binary_name(), "test-bin");
        assert_eq!(id.recommended_format(), "gguf");
        assert!(id.is_supported());
        assert!(id.is_registered());
        assert_eq!(EngineId::parse("te"), Some(TEST_ENGINE.id));
        assert!(EngineId::all().contains(&TEST_ENGINE.id));
        clear_for_test();
    }

    #[test]
    fn unknown_id_is_open_but_not_supported() {
        let _guard = TEST_CATALOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_for_test();
        let id = EngineId::new("brand_new_engine");
        assert_eq!(id.as_str(), "brand_new_engine");
        assert!(!id.is_supported());
        assert_eq!(id.display_name(), "brand_new_engine");
        clear_for_test();
    }

    #[test]
    fn engine_id_is_copy_and_serde_transparent() {
        let a = EngineId::new("llama_cpp");
        let b = a; // Copy
        assert_eq!(a, b);
        let json = serde_json::to_string(&a).unwrap();
        assert_eq!(json, "\"llama_cpp\"");
        let back: EngineId = serde_json::from_str(&json).unwrap();
        assert_eq!(back, EngineId::LlamaCpp);
    }
}
