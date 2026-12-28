//! 媒体生成 provider 实现清单。
//!
//! 新增后端 = 新建一个 `providers/<name>.rs` 实现 `MediaProvider`，
//! 在本清单加一行。网关 handler / 路由 / core / engine 框架代码零改动。

pub mod audio_service;
pub mod comfyui;

use super::provider::MediaProviderRegistration;

/// 内置媒体 provider 清单（唯一来源）。
pub static BUILTIN_MEDIA_PROVIDERS: &[MediaProviderRegistration] = &[
    MediaProviderRegistration {
        id: "comfyui",
        factory: comfyui::comfyui_provider,
    },
    MediaProviderRegistration {
        id: "audio-service",
        factory: audio_service::audio_service_provider,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_provider_ids_unique() {
        let mut ids = std::collections::BTreeSet::new();
        for r in BUILTIN_MEDIA_PROVIDERS {
            assert!(ids.insert(r.id), "重复 provider id: {}", r.id);
        }
    }
}
