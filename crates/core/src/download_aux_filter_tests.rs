use super::is_auxiliary_gguf;

/// 辅助数据必须被筛掉，否则用户会下到不能部署的文件。
#[test]
fn filters_non_model_gguf() {
    for name in [
        "imatrix_unsloth.gguf",
        "model-imatrix.gguf",
        "mmproj-model-f16.gguf",
        "lora-adapter.gguf",
        "Qwen3.8-27B-BF16-00001-of-00002.gguf",
        "model-00002-of-00003.gguf",
    ] {
        assert!(
            is_auxiliary_gguf(name),
            "`{name}` 是辅助数据，不应出现在可下载列表里"
        );
    }
}

/// 正常模型权重不能被误伤。
#[test]
fn keeps_real_model_gguf() {
    for name in [
        "qwen2.5-0.5b-instruct-q4_k_m.gguf",
        "qwen2.5-7b-instruct-fp16.gguf",
        "llama-3.2-3b-q8_0.gguf",
    ] {
        assert!(!is_auxiliary_gguf(name), "`{name}` 是正常模型，不应被过滤");
    }
}
