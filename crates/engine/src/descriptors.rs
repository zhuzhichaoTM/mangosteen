//! 引擎自述元数据清单（军规二 · 元数据的唯一真相源）。
//!
//! ## 设计
//!
//! 每种推理引擎在这里声明一份 [`EngineDescriptor`]：展示名、能力表、模型格式、
//! 二进制名、安装地址来源、媒体 provider、远端节点依赖等**全部形态元数据**。
//! 上层（core / provider / orchestration / gateway / cli）只按 `EngineId` 从
//! catalog 查询，不再出现任何引擎名 `match`。
//!
//! ## 新增引擎
//!
//! 1. 新建 `crates/engine/src/<engine>.rs` 实现 `EnginePlugin` 并导出 `REGISTRATION`；
//! 2. 在本文件加一条 `DESCRIPTOR`（引擎自述）；
//! 3. 在 `lib.rs` 的 `mod` 段与两处清单各加一行。
//!
//! core / gateway / provider / cli **零改动**。
//!
//! ## 为什么 descriptor 集中在 engine crate 而不是各引擎文件
//!
//! 与 `BUILTIN_REGISTRATIONS` 保持同构：一份可读的清单能一眼看全「有哪些引擎、
//! 各自什么形态」。descriptor 内容仍是引擎自己的知识，不是框架强加的元数据。

use mangosteen_core::config::{ApiKeyMode, EngineCapabilities};
use mangosteen_core::engine_catalog::{EngineDescriptor, EngineId, InstallSource};

/// llama.cpp 引擎自述。
pub static LLAMA_CPP_DESCRIPTOR: EngineDescriptor = EngineDescriptor {
    id: EngineId::LlamaCpp,
    display_name: "llama.cpp",
    aliases: &["llamacpp", "llama.cpp"],
    supported: true,
    registered: true,
    reuses_external_service: false,
    model_format: "gguf",
    binary_name: "llama-server",
    capabilities: EngineCapabilities {
        health_path: "/v1/models",
        default_port: 8080,
        fixed_port: None,
        default_image_id: None,
        supports_tls: true,
        api_key_mode: ApiKeyMode::File,
        model_path_flags: &["--model", "-m", "--mmproj", "--model-draft"],
        pid_name: "llama-server",
        supports_model_path: true,
    },
    media_provider: None,
    node_dependencies: &[],
    install_source: InstallSource::LlamaServerWithLegacyGpu,
};

/// Strata 引擎自述。
pub static STRATA_DESCRIPTOR: EngineDescriptor = EngineDescriptor {
    id: EngineId::Strata,
    display_name: "Strata",
    aliases: &[],
    supported: true,
    registered: true,
    reuses_external_service: false,
    model_format: "gguf",
    binary_name: "strata",
    capabilities: EngineCapabilities {
        health_path: "/v1/models",
        default_port: 8080,
        fixed_port: None,
        default_image_id: None,
        supports_tls: false,
        api_key_mode: ApiKeyMode::Env,
        model_path_flags: &["--model"],
        pid_name: "strata",
        supports_model_path: false,
    },
    media_provider: None,
    node_dependencies: &[],
    install_source: InstallSource::StrataInstall,
};

/// vLLM 引擎自述。
pub static VLLM_DESCRIPTOR: EngineDescriptor = EngineDescriptor {
    id: EngineId::Vllm,
    display_name: "vLLM",
    aliases: &[],
    supported: true,
    registered: true,
    reuses_external_service: false,
    model_format: "safetensors",
    binary_name: "vllm",
    capabilities: EngineCapabilities {
        health_path: "/health",
        default_port: 8000,
        fixed_port: None,
        default_image_id: Some("compshareImage-1t4y5aeosple"),
        supports_tls: false,
        api_key_mode: ApiKeyMode::File,
        model_path_flags: &["--model"],
        pid_name: "vllm",
        supports_model_path: true,
    },
    media_provider: None,
    node_dependencies: &[],
    install_source: InstallSource::None,
};

/// ComfyUI 引擎自述（diffusion 图像 / 视频生成）。
///
/// `media_provider = "comfyui"` 让网关把 `/v1/videos|images` 路由到对应媒体
/// provider；换用其它视频后端时只需改这里与 provider 注册表，网关框架不动。
/// `node_dependencies = ["git"]`：ComfyUI 自定义节点安装需要 git，platform
/// 通用 API 负责在远端安装，platform 不认识 ComfyUI。
/// `fixed_port = Some(8188)` 是 H3 复刻包/平台自启基线并阻止对话上下文扩展；
/// 其它 ComfyUI bundle 由模板 `--comfyui-port` 声明独立端口（如 sdxl-base 8189），
/// 经 `EnginePlugin::declared_port` 优先生效，三者互不干扰。
pub static COMFYUI_DESCRIPTOR: EngineDescriptor = EngineDescriptor {
    id: EngineId::ComfyUI,
    display_name: "ComfyUI",
    aliases: &["comfy_ui"],
    supported: true,
    registered: true,
    reuses_external_service: false,
    model_format: "safetensors",
    binary_name: "python",
    capabilities: EngineCapabilities {
        health_path: "/system_stats",
        default_port: 8188,
        fixed_port: Some(8188),
        default_image_id: None,
        supports_tls: false,
        api_key_mode: ApiKeyMode::None,
        model_path_flags: &[],
        pid_name: "python",
        supports_model_path: false,
    },
    media_provider: Some("comfyui"),
    node_dependencies: &["git"],
    install_source: InstallSource::None,
};

/// audio-service 引擎自述（OpenAI 兼容 ASR / TTS · 常驻音频服务）。
///
/// `media_provider = "audio-service"` 让网关把 `/v1/audio/*` 路由到对应
/// 媒体 provider；与 ComfyUI 一样，网关框架不认识具体音频后端。
pub static AUDIO_SERVICE_DESCRIPTOR: EngineDescriptor = EngineDescriptor {
    id: EngineId::from_static("audio-service"),
    display_name: "audio-service",
    aliases: &["audio_service"],
    supported: true,
    registered: true,
    reuses_external_service: false,
    model_format: "onnx",
    binary_name: "python",
    capabilities: EngineCapabilities {
        health_path: "/health",
        default_port: 8001,
        fixed_port: Some(8001),
        default_image_id: None,
        supports_tls: false,
        api_key_mode: ApiKeyMode::None,
        model_path_flags: &[],
        pid_name: "python",
        supports_model_path: false,
    },
    media_provider: Some("audio-service"),
    node_dependencies: &[],
    install_source: InstallSource::None,
};

/// 全部内置引擎自述（清单唯一来源）。
pub static BUILTIN_DESCRIPTORS: &[&EngineDescriptor] = &[
    &LLAMA_CPP_DESCRIPTOR,
    &STRATA_DESCRIPTOR,
    &VLLM_DESCRIPTOR,
    &COMFYUI_DESCRIPTOR,
    &AUDIO_SERVICE_DESCRIPTOR,
];

/// 把引擎自述安装进 core catalog。进程级幂等，可在任意入口重复调用。
pub fn install_catalog() {
    mangosteen_core::engine_catalog::install(BUILTIN_DESCRIPTORS);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_descriptors_have_unique_ids() {
        let mut ids = std::collections::BTreeSet::new();
        for d in BUILTIN_DESCRIPTORS {
            assert!(ids.insert(d.id), "重复引擎 id: {}", d.id);
        }
    }

    #[test]
    fn descriptor_metadata_is_self_described() {
        assert!(LLAMA_CPP_DESCRIPTOR.capabilities.supports_tls);
        assert_eq!(STRATA_DESCRIPTOR.capabilities.api_key_mode, ApiKeyMode::Env);
        assert_eq!(COMFYUI_DESCRIPTOR.media_provider, Some("comfyui"));
        assert!(COMFYUI_DESCRIPTOR.node_dependencies.contains(&"git"));
        assert_eq!(
            AUDIO_SERVICE_DESCRIPTOR.media_provider,
            Some("audio-service")
        );
        assert_eq!(AUDIO_SERVICE_DESCRIPTOR.capabilities.default_port, 8001);
    }
}
