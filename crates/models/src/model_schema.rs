//! 模型 schema 分区（从 lib.rs 拆出，扁平前缀子模块）。
use super::*;

/* ================================================================= 模型 schema */

/// 模型专属的模板解释器。
///
/// 每个受支持的模型实现一份：把该模型模板正文里的字段（可能带
/// 模型特有的嵌套结构，如 `speculative`/`multimodal`）翻译成
/// [`ModelDeploySpec`]。这样「不同模型不同解析」是显式的、可测的。
pub trait ModelTemplateSchema: Send + Sync {
    /// 该 schema 负责的模型名（与 UI 模型下拉框的值一致）。
    fn model_names(&self) -> &'static [&'static str];

    /// 把原始模板解释成部署规格。
    fn parse(&self, raw: &RawTemplate) -> MnResult<ModelDeploySpec>;
}

/// 按模板正文自动选 schema（2026-11-23 用户裁决：新增模型文件即扩展，
/// 不再依赖静态 SCHEMAS 数组注册）。
///
/// 选择规则（按模板正文的 `engine:` / `framework:` 字段 + 嵌套结构 + model_id + model 名）：
/// - `engine: strata` → QwenFlashNextSchema（Strata 三级存储 MoE）
/// - `framework: llama.cpp` + 有 `speculative:` 或 `multimodal:` 嵌套 → Qwen38Schema
/// - `framework: llama.cpp` + 无特殊嵌套 → SimpleGgufSchema（单文件 GGUF）
/// - 无 engine/framework 声明时：按 model_id + 传入的 model 名推断（qwen3.8-27b → Qwen38Schema，
///   其余 → SimpleGgufSchema），兼容旧模板/测试
///
/// 新增模型 = 新建 `src/<model>.rs`（模板正文声明 engine/framework）→ 自动选对 schema。
pub fn schema_for_text_with_model(
    model: &str,
    text: &str,
) -> Option<&'static dyn ModelTemplateSchema> {
    let raw = parse_raw(text).ok()?;
    let engine = raw.get("engine").unwrap_or("").trim().to_lowercase();
    if engine == "comfyui" {
        return Some(&ComfyUISchema);
    }
    if engine == "audio-service" {
        return Some(&AudioServiceSchema);
    }
    if engine == "vllm" {
        return Some(&Qwen4VllmSchema);
    }
    if engine == "strata" {
        return Some(&QwenFlashNextSchema);
    }
    // llama.cpp（默认）：按嵌套结构区分
    if raw.nested.contains_key("speculative") || raw.nested.contains_key("multimodal") {
        return Some(&Qwen38Schema);
    }
    // 无 engine/framework 声明时：按 model_id + 传入的 model 名推断（兼容旧模板/测试）
    let model_id = raw.get("model_id").unwrap_or("").trim().to_lowercase();
    let combined = format!("{model_id} {model} {text}").to_lowercase();
    if combined.contains("qwen3.8-27b")
        || combined.contains("uncensored")
        || text.contains("parallel:")
    {
        return Some(&Qwen38Schema);
    }
    Some(&SimpleGgufSchema)
}

/// 兼容旧调用：按模型名查 schema（仅用于测试/兼容）。
pub fn schema_for(model: &str) -> Option<&'static dyn ModelTemplateSchema> {
    let combined = model.trim().to_lowercase();
    if combined.contains("qwen3.8-27b") || combined.contains("uncensored") {
        return Some(&Qwen38Schema);
    }
    if combined.contains("flash-next") || combined.contains("qwen3.6") {
        return Some(&QwenFlashNextSchema);
    }
    Some(&SimpleGgufSchema)
}

/// 全部已注册 schema（供测试与兼容）。
#[allow(dead_code)]
static SCHEMAS: &[&dyn ModelTemplateSchema] = &[
    &SimpleGgufSchema,
    &Qwen38Schema,
    &QwenFlashNextSchema,
    &Qwen4VllmSchema,
    &ComfyUISchema,
    &AudioServiceSchema,
];

/// 当前支持的模型清单（从 BUILTIN_TEMPLATES 提取，供 CLI/UI 展示与校验）。
///
/// 不再依赖静态 SCHEMAS 数组——模型清单由 `src/` 下的模板文件自动决定。
/// 去重（同一模型只保留一个 `default` 槽位；变体作为独立 model_id 注册）。
pub fn supported_models() -> Vec<&'static str> {
    let mut seen = std::collections::HashSet::new();
    BUILTIN_TEMPLATES
        .iter()
        .filter_map(|(m, _, _, _)| if seen.insert(*m) { Some(*m) } else { None })
        .collect()
}

// 内置配置模板：`(模型名, 槽位名, 显示名, 正文)`。
//
// ## 为什么内置模板也放这里
//

/* ------------------------------------------------------------ 通用单文件模型 */

/// 通用 GGUF 单文件模型（无多模态、无投机解码）。
///
/// 覆盖 Qwen2.5 系列这类「一个 gguf 就是全部」的模型。字段都是模板
/// 通用字段，因此实现很短。
pub struct SimpleGgufSchema;

impl ModelTemplateSchema for SimpleGgufSchema {
    fn model_names(&self) -> &'static [&'static str] {
        // 必须与部署页「模型名称」下拉框**完全一致**。
        // 多注册一个名字会让设置页出现部署页根本没有的选项——用户配了
        // 模板却无法在部署时选中，等于配了个死配置。
        &["qwen2.5-0.5b"]
    }

    fn parse(&self, raw: &RawTemplate) -> MnResult<ModelDeploySpec> {
        let model_file = require(raw, "model")?;
        let download_url = main_url(raw, &model_file)?;
        Ok(ModelDeploySpec {
            template_name: raw.name.clone(),
            engine: raw
                .get("engine")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            sha256: raw
                .get("sha256")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            alias: raw
                .get("alias")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            image_id: None,
            engine_install_requirement: None,
            model_file,
            download_url,
            aux_files: Vec::new(),
            context: raw.get_u32("context").unwrap_or(8192),
            gpu_layers: raw.get_u32("gpu_layers").unwrap_or(99),
            batch: raw.get_u32("batch").unwrap_or(512),
            ubatch: raw.get_u32("ubatch").unwrap_or(128),
            threads: None,
            // 缺省 f16（不量化）：q4_0 KV 兜底会静默毁掉多轮对话质量
            // （V cache 4bit 精度坍缩，2026-11-30 实测）；显存不足时由
            // 估算器沿 DOWNGRADE_CHAIN 自动降档。
            cache_k: raw.get("cache_k").unwrap_or("f16").to_string(),
            cache_v: raw.get("cache_v").unwrap_or("f16").to_string(),
            flash_attn: raw.get_bool("flash_attn").unwrap_or(false),
            // 内置模型资源预编码：qwen2.5-0.5b @ 8K ctx，f16 KV 约 400MB，
            // 显存/内存/磁盘按需求预估，写死避免与 llama.cpp 公式误估。
            resource_vram_bytes: raw.get_u64("resource_vram_bytes"),
            resource_memory_bytes: raw.get_u64("resource_memory_bytes"),
            resource_disk_bytes: raw.get_u64("resource_disk_bytes"),
            mmproj: None,
            draft_model: None,
            draft_gpu_layers: None,
            draft_n_max: None,
            draft_cache_k: None,
            draft_cache_v: None,
            spec_type: None,
            extra_args: extra_args_llama(raw),
            model_params: parse_model_params(raw),
            gpu_profiles: parse_gpu_profiles(raw)?,
        })
    }
}

/// llama.cpp 通用单文件模板的 extra_args：模板里出现的 llama.cpp 专属
/// 开关/参数原样透传给引擎适配器。
///
/// 与 `Qwen38Schema` 的差别：不解析 `parallel`/`image_max_tokens` 等
/// 多模态专属字段——0.5B 是纯文本模型，没有这些需求；但 `ubatch` /
/// `cache_reuse` / `jinja` / `metrics` 是通用 llama.cpp 参数，必须支持
/// （否则 0.5B 模板写了也不生效，2026-11-30 实测）。
fn extra_args_llama(raw: &RawTemplate) -> Vec<String> {
    let mut extra_args = Vec::new();
    // `ubatch` 字段名与 CLI 不同名（`--ubatch-size`），单独映射
    if let Some(v) = raw.get_u32("ubatch") {
        extra_args.push("--ubatch-size".to_string());
        extra_args.push(v.to_string());
    }
    if let Some(v) = raw.get_u32("cache_reuse") {
        extra_args.push("--cache-reuse".to_string());
        extra_args.push(v.to_string());
    }
    // RoPE 外推（YaRN / Linear）：原生上下文 → 目标上下文。
    //   rope_scaling: yarn|linear   → --rope-scaling
    //   rope_factor:  N             → --rope-scale（缩放倍率）
    //   rope_orig_ctx: M            → --yarn-orig-ctx（原始训练上下文）
    if let Some(v) = raw.get("rope_scaling") {
        extra_args.push("--rope-scaling".to_string());
        extra_args.push(v.trim().to_string());
    }
    if let Some(v) = raw.get_u32("rope_factor") {
        extra_args.push("--rope-scale".to_string());
        extra_args.push(v.to_string());
    }
    if let Some(v) = raw.get_u32("rope_orig_ctx") {
        extra_args.push("--yarn-orig-ctx".to_string());
        extra_args.push(v.to_string());
    }
    for key in ["jinja", "metrics"] {
        if raw.get_bool(key).unwrap_or(false) {
            extra_args.push(format!("--{key}"));
        }
    }
    extra_args
}

/* ------------------------------------------- Qwen3.8-27B（多模态 + 投机解码） */

/// Qwen3.8-27B 系列：主模型 + mmproj + MTP draft + 一组专属参数。
///
/// 与通用 schema 的差别集中在这里：辅助模型清单、多模态投影、
/// 投机解码参数都只对这类模型有意义，因此解析逻辑独立成一份。
pub struct Qwen38Schema;

impl ModelTemplateSchema for Qwen38Schema {
    fn model_names(&self) -> &'static [&'static str] {
        // 一个 schema 服务两个 model_id：default（外置 MTP draft）与
        // uncensored（内嵌 MTP 头，无外置 draft）。parse 逻辑完全一致，
        // 差异由模板正文的 `speculative:` 字段表达。
        &["qwen3.8-27b", "qwen3.8-27b-uncensored"]
    }

    fn parse(&self, raw: &RawTemplate) -> MnResult<ModelDeploySpec> {
        let model_file = require(raw, "model")?;
        let download_url = main_url(raw, &model_file)?;

        // 辅助模型：模板里每项形如 `文件名 (中文备注)`
        let aux_files: Vec<AuxFile> = raw
            .get_list("auxiliary_models")
            .iter()
            .filter_map(|item| {
                let file_name = first_token(item)?;
                Some(AuxFile {
                    url: sibling_url(&download_url, &file_name),
                    sha256: builtin_file_sha256(
                        raw.get("model_id").unwrap_or(""),
                        &file_name.to_lowercase(),
                    ),
                    file_name,
                    // mmproj / MTP draft 均为可选辅助：失败跳过不阻断
                    required: false,
                })
            })
            .collect();

        // 多模态投影：优先 multimodal.mmproj，其次辅助清单里的 mmproj*
        let mmproj = raw
            .get_nested("multimodal", "mmproj")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                aux_files
                    .iter()
                    .find(|a| a.file_name.starts_with("mmproj"))
                    .map(|a| a.file_name.clone())
            });

        // 投机解码
        let draft_model = raw
            .get_nested("speculative", "draft_model_path")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let draft_gpu_layers = raw
            .get_nested("speculative", "draft_gpu_layers")
            .and_then(|s| s.trim().parse::<u32>().ok());
        let draft_n_max = raw
            .get_nested("speculative", "draft_n_max")
            .and_then(|s| s.trim().parse::<u32>().ok());
        // 投机解码 KV 精度与类型（2026-11-30 补全死字段）：
        // 模板 `speculative.draft_cache_k/draft_cache_v/type` 原本写了
        // 但从未解析，导致 `--spec-draft-type-k/v` 和 `--spec-type`
        // 始终回落到主模型 KV/硬编码 draft-mtp。
        let draft_cache_k = raw
            .get_nested("speculative", "draft_cache_k")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let draft_cache_v = raw
            .get_nested("speculative", "draft_cache_v")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let spec_type = raw
            .get_nested("speculative", "type")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        // 模型专属的额外参数：只有真正有值才下发，避免覆盖引擎默认。
        //
        // ## 这些字段为什么走 extra_args 而不是 LocalPlan 结构
        //
        // `LocalPlan` 是「推理意图」的通用表达（上下文、层数、KV 精度…），
        // 每个引擎适配器都要能解释它。而 `ubatch` / `cache-reuse` / `jinja`
        // / `metrics` 是 **llama.cpp 专属开关**，塞进 LocalPlan 会强迫别的
        // 引擎适配器为它们写空实现。放进 `extra_args` 由适配器原样透传，
        // 语义边界更干净。
        //
        // ## 为什么必须显式下发 ubatch
        //
        // 模板里 `ubatch: 512` 曾经只被解析进 `ModelDeploySpec.ubatch`
        // 却从未翻译成 CLI 参数——一个彻头彻尾的**死字段**：用户改了它，
        // 进程命令行毫无变化，实测最终启动命令里根本没有 `--ubatch-size`。
        // 现在把它接进 extra_args，模板写什么就下发什么。
        let mut extra_args = Vec::new();
        for key in ["parallel", "image_max_tokens", "mtmd_batch_max_tokens"] {
            if let Some(v) = raw.get(key) {
                extra_args.push(format!("--{}", key.replace('_', "-")));
                extra_args.push(v.to_string());
            }
        }
        // `ubatch` 字段名与 CLI 不同名（`--ubatch-size`），单独映射
        if let Some(v) = raw.get_u32("ubatch") {
            extra_args.push("--ubatch-size".to_string());
            extra_args.push(v.to_string());
        }
        // 下列为「开关型/单值型」参数：模板给了值就下发。
        // 布尔开关（jinja / metrics）约定写 `on`/`true`/`yes` 即为启用。
        if let Some(v) = raw.get_u32("cache_reuse") {
            extra_args.push("--cache-reuse".to_string());
            extra_args.push(v.to_string());
        }
        for key in ["jinja", "metrics"] {
            if raw.get_bool(key).unwrap_or(false) {
                extra_args.push(format!("--{key}"));
            }
        }
        if let Some(n) = draft_n_max {
            extra_args.push("--spec-draft-n-max".to_string());
            extra_args.push(n.to_string());
        }

        Ok(ModelDeploySpec {
            template_name: raw.name.clone(),
            engine: raw
                .get("engine")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            sha256: raw
                .get("sha256")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            alias: raw
                .get("alias")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            image_id: None,
            engine_install_requirement: None,
            model_file,
            download_url,
            aux_files,
            context: raw.get_u32("context").unwrap_or(65536),
            gpu_layers: raw.get_u32("gpu_layers").unwrap_or(99),
            batch: raw.get_u32("batch").unwrap_or(2048),
            ubatch: raw.get_u32("ubatch").unwrap_or(512),
            threads: None,
            // 缺省 f16（不量化）：q4_0 KV 兜底会静默毁掉多轮对话质量
            // （V cache 4bit 精度坍缩，2026-11-30 实测）；显存不足时由
            // 估算器沿 DOWNGRADE_CHAIN 自动降档。
            cache_k: raw.get("cache_k").unwrap_or("f16").to_string(),
            cache_v: raw.get("cache_v").unwrap_or("f16").to_string(),
            flash_attn: raw.get_bool("flash_attn").unwrap_or(true),
            // 内置模型资源预编码：qwen3.8-27b @ 65K ctx，q8 KV + MTP draft，
            // 显存/内存/磁盘按需求预估，写死避免与 llama.cpp 公式误估。
            resource_vram_bytes: raw.get_u64("resource_vram_bytes"),
            resource_memory_bytes: raw.get_u64("resource_memory_bytes"),
            resource_disk_bytes: raw.get_u64("resource_disk_bytes"),
            mmproj,
            draft_model,
            draft_gpu_layers,
            draft_n_max,
            draft_cache_k,
            draft_cache_v,
            spec_type,
            extra_args,
            model_params: parse_model_params(raw),
            gpu_profiles: parse_gpu_profiles(raw)?,
        })
    }
}

/* ------------------------------- Qwen3.8-Flash-Next 125B（Strata 引擎 · 三级存储 MoE） */

/// Qwen3.8-Flash-Next 125B：MoE 模型，由 Strata 引擎加载。
///
/// 与 Qwen38Schema 的关键差别：
/// - `engine: strata` 显式声明推理引擎，编排层据此分发到 StrataEngine 插件。
/// - 模型由 Strata 自管（`strata launch --family qwen --model IQ3_S`），
///   而非 llama-server 的 `--model <path>`。Mangosteen 仍把 GGUF 下到
///   `{workdir}/models/`，启动时 `--data-dir` 指向同目录供 Strata 发现复用。
/// - `family`/`model_quant`/`kv`/`mtp`/`vision` 等 Strata 专属参数透传到
///   `extra_args`，由 StrataEngine::launch_config 拼成 `--family/--model/--kv/--mtp/--vision`。
/// - 双分片（00001 主权重 + 00002 N-gram 表）：主文件走 `model`，分片2
///   走 `auxiliary_models`，下载链路完全复用。
pub struct QwenFlashNextSchema;

impl ModelTemplateSchema for QwenFlashNextSchema {
    fn model_names(&self) -> &'static [&'static str] {
        &["qwen3.8-flash-next-125b", "qwen3.6-35b-a3b"]
    }

    fn parse(&self, raw: &RawTemplate) -> MnResult<ModelDeploySpec> {
        // model: 支持多文件分片（逗号分隔）——2026-11-23 用户裁决：
        // 分片（如 IQ2_XS 的 00001/00002）也是主模型的一部分。
        // 第一个文件是「主文件」（决定 download_url 的拼接基准），
        // 其余分片追加为 aux_files（下载链路完全复用，Strata --data-dir
        // 自动发现同目录全部分片）。
        let model_files: Vec<String> = require(raw, "model")?
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let Some(main_rel) = model_files.first().cloned() else {
            return Err(mangosteen_core::MnError::config(
                "config_template",
                "模板 `model` 字段为空：至少需要一个模型文件名",
            ));
        };
        let download_url = main_url(raw, &main_rel)?;
        // download_url 的拼接基准（resolve/main/ 之前），供分片与 aux 使用
        let base = download_url
            .rsplit_once("resolve/main/")
            .map(|(b, _)| format!("{b}resolve/main/"))
            .unwrap_or_else(|| download_url.clone());

        // 落盘文件名取 basename（2026-12-07 修正）：Strata 0.2.28 的 qwen4
        // GGUF 构建把模型文件平铺在 {data_dir}/models/qwen4-35b-a3b/（无
        // quant 子目录，setup.py qwen4_folder），`model:` 字段里的
        // `UD-Q4_K_XL/` 只是仓库相对路径。下载 URL 必须保留完整相对路径
        //（否则 404），但 file_name 若带子目录会把文件下到
        // models/qwen4-35b-a3b/UD-Q4_K_XL/，Strata 找不到已下载文件而
        // 重复下载 36GB。对无子目录的模板（qwen3.8-flash-next 等）basename
        // 与原值相同，行为不变。
        let flat = |rel: &str| -> String { rel.rsplit('/').next().unwrap_or(rel).to_string() };
        let main_file = flat(&main_rel);

        // 分片 2..N：作为 aux_files（下载清单统一遍历主+aux）
        // required=true：分片是主模型的一部分，下载失败必须阻断部署
        //（2026-11-23 修复：之前走可选路径，失败被跳过导致 Strata 缺分片）。
        let shard_files: Vec<AuxFile> = model_files
            .iter()
            .skip(1)
            .map(|rel| AuxFile {
                url: format!("{base}{rel}"),
                sha256: builtin_file_sha256(
                    raw.get("model_id").unwrap_or(""),
                    &flat(rel).to_lowercase(),
                ),
                file_name: flat(rel),
                required: true,
            })
            .collect();

        // 辅助文件：mmproj 等可选件。
        //
        // auxiliary_models 里写相对于仓库根的路径（如 `IQ3_S/xxx.gguf`），
        // 从主模型 download_url 提取 `resolve/main/` 之前的 base 拼接，
        // 避免 sibling_url 把目录再拼一次造成 `IQ3_S/IQ3_S/` 双前缀。
        let mut aux_files: Vec<AuxFile> = raw
            .get_list("auxiliary_models")
            .iter()
            .filter_map(|item| {
                let rel = first_token(item)?;
                // URL 保留仓库相对路径（含 quant 子目录），落盘名取 basename
                //（与主文件/shard 的平铺策略一致，见上方 flat 注释）
                let file_name = flat(&rel);
                Some(AuxFile {
                    url: format!("{base}{rel}"),
                    sha256: builtin_file_sha256(
                        raw.get("model_id").unwrap_or(""),
                        &file_name.to_lowercase(),
                    ),
                    file_name,
                    // mmproj 为可选辅助：失败跳过不阻断
                    required: false,
                })
            })
            .collect();
        // 分片追加在 aux 清单前面（主模型分片优先下载）
        shard_files.into_iter().for_each(|s| aux_files.insert(0, s));

        // Strata 专属参数 → extra_args（由 StrataEngine 插件拼成 CLI flags）
        //
        // Strata launch 官方支持的 flag（与官方 release 文档一致）：
        //   --family <family>   模型家族，如 qwen
        //   --model <quant>     量化档位，如 IQ3_S
        //   --data-dir <dir>    数据目录，Strata 自管模型存储
        //   --context <N>       上下文长度，如 65536
        //   --vision <on/off>   视觉模态开关
        //   --kv <type>        KV 缓存精度（int8/q4_0 等）
        //   --mtp              启用 MTP 投机解码
        //   --parallel <N>     并发数
        //   --yes               跳过交互确认
        //   --no-tui            后台无界面运行
        //
        // 以下为 llama.cpp 专属参数，Strata 不支持（Strata 内部自管）：
        //   --flash_attn / --batch / --ubatch / --gpu-layers
        //   cache_k / cache_v 等均为占位字段，不翻译为 CLI。
        let mut extra_args: Vec<String> = Vec::new();
        if let Some(family) = raw.get("family") {
            extra_args.push("--family".into());
            extra_args.push(family.trim().to_string());
        }
        if let Some(quant) = raw.get("model_quant") {
            extra_args.push("--model".into());
            extra_args.push(quant.trim().to_string());
        }
        if let Some(vision) = raw.get("vision") {
            extra_args.push("--vision".into());
            extra_args.push(vision.trim().to_string());
        }
        if let Some(ctx) = raw.get_u32("context") {
            extra_args.push("--context".into());
            extra_args.push(ctx.to_string());
        }
        if let Some(kv) = raw.get("kv") {
            extra_args.push("--kv".into());
            extra_args.push(kv.trim().to_string());
        }
        if let Some(mtp) = raw.get("mtp") {
            let v = mtp.trim().to_lowercase();
            if v == "on" || v == "true" || v == "yes" {
                extra_args.push("--mtp".into());
                extra_args.push("on".into());
            }
        }
        if let Some(par) = raw.get("parallel") {
            extra_args.push("--parallel".into());
            extra_args.push(par.trim().to_string());
        }
        // --yes --no-tui 由 StrataEngine::launch_config 强制追加，这里不再重复

        Ok(ModelDeploySpec {
            template_name: raw.name.clone(),
            engine: raw
                .get("engine")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            sha256: raw
                .get("sha256")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            alias: raw
                .get("alias")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            image_id: raw
                .get("image_id")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            engine_install_requirement: None,
            model_file: main_file,
            download_url,
            aux_files,
            context: raw.get_u32("context").unwrap_or(65536),
            gpu_layers: raw.get_u32("gpu_layers").unwrap_or(99),
            batch: raw.get_u32("batch").unwrap_or(2048),
            ubatch: raw.get_u32("ubatch").unwrap_or(512),
            threads: None,
            cache_k: raw.get("cache_k").unwrap_or("q8_0").to_string(),
            cache_v: raw.get("cache_v").unwrap_or("q8_0").to_string(),
            flash_attn: raw.get_bool("flash_attn").unwrap_or(true),
            // 内置模型资源预编码：Strata 引擎三级存储（GGUF 在内存/磁盘），
            // 显存只需专家热缓存；resource_* 写死避免被 llama.cpp 公式误估。
            resource_vram_bytes: raw.get_u64("resource_vram_bytes"),
            resource_memory_bytes: raw.get_u64("resource_memory_bytes"),
            resource_disk_bytes: raw.get_u64("resource_disk_bytes"),
            mmproj: None,
            draft_model: None,
            draft_gpu_layers: None,
            draft_n_max: None,
            draft_cache_k: None,
            draft_cache_v: None,
            spec_type: None,
            extra_args,
            model_params: parse_model_params(raw),
            gpu_profiles: parse_gpu_profiles(raw)?,
        })
    }
}

/* ================================================== vLLM FP8 整仓库 schema */

/// vLLM FP8 整仓库模板 schema（`engine: vllm` 分发）。
///
/// 与 GGUF 单文件 schema 的根本差异：**下载单位是仓库而不是文件**。
/// safetensors 多分片 + config/tokenizer 等配置文件构成一个 HuggingFace
/// 仓库，由 vLLM 插件的 `download_model` 整仓库预取（`hf download`），
/// 因此：
/// * `download_url` = `{source}/{repository}`（不是 `resolve/main/<file>`）；
/// * `model_file` = 仓库名（模型落位目录名）；
/// * `aux_files` 恒空（无单文件白名单，`HASHES` 为空表）；
/// * vLLM 吞吐参数（§2.3）进 `extra_args`，由 VllmEngine 拼成 serve flags。
pub struct Qwen4VllmSchema;

/// 为 vLLM 模板生成 `--hf-overrides` 的 JSON 值（仅在声明 `rope_scaling` 时）。
///
/// 模板字段：`rope_scaling: yarn|linear`、`rope_factor: N`、`rope_orig_ctx: M`、`context: T`。
/// 输出包含 `max_position_embeddings`，使 vLLM 的 derived_max_model_len 直接等于
/// 目标上下文，避免触发 `VLLM_ALLOW_LONG_MAX_MODEL_LEN` 的原生上限报错。
fn hf_overrides_for_rope(raw: &RawTemplate) -> Option<String> {
    let rope_type = raw
        .get("rope_scaling")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())?;
    let orig_ctx = raw.get_u32("rope_orig_ctx").unwrap_or(32768) as u64;
    let target_ctx = raw.get_u32("context").map(u64::from);
    let factor = raw
        .get_u32("rope_factor")
        .map(u64::from)
        .unwrap_or_else(|| target_ctx.unwrap_or(orig_ctx * 2).div_ceil(orig_ctx).max(1));
    let max_pos = target_ctx.unwrap_or(orig_ctx.saturating_mul(factor)).max(1);
    Some(format!(
        "{{\"rope_scaling\": {{\"rope_type\": \"{rope_type}\", \"factor\": {factor}, \"original_max_position_embeddings\": {orig_ctx}}}, \"max_position_embeddings\": {max_pos}}}"
    ))
}

impl ModelTemplateSchema for Qwen4VllmSchema {
    fn model_names(&self) -> &'static [&'static str] {
        &["qwen4-35b-a3b-fp8"]
    }

    fn parse(&self, raw: &RawTemplate) -> MnResult<ModelDeploySpec> {
        let source = raw
            .get("source")
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                mangosteen_core::MnError::config(
                    "config_template",
                    "vLLM 模板缺少 `source`（下载站点，如 https://hf-mirror.com）",
                )
            })?;
        let repository = require(raw, "repository")?;
        // 整仓库地址（不是文件 URL）：VllmEngine::download_model 从中提取
        // repo 并 `hf download <repo>`，`model_file` 为落位目录名。
        let download_url = format!("{source}/{repository}");
        let model_file = repository
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                mangosteen_core::MnError::config(
                    "config_template",
                    format!("vLLM 模板 `repository` 字段无效：{repository}"),
                )
            })?
            .to_string();

        // vLLM serve 吞吐参数（设计文档 §2.3）。`--max-model-len` 以模板
        // context 为初值；用户 --context 覆盖由 VllmEngine::launch_config
        // 统一处理（剥离模板值，注入 plan.context_size，与 Strata 同策略）。
        // 注意：FP8 checkpoint 自带量化元数据，vLLM 自动识别——不传
        // `--quantization`（传了反而会用非内核路径重量化）。
        let mut extra_args: Vec<String> = vec![
            "--max-model-len".into(),
            raw.get_u32("context").unwrap_or(65536).to_string(),
            "--max-num-seqs".into(),
            raw.get_u32("max_num_seqs").unwrap_or(16).to_string(),
            "--max-num-batched-tokens".into(),
            raw.get_u32("max_num_batched_tokens")
                .unwrap_or(8192)
                .to_string(),
        ];
        if raw.get_bool("enable_chunked_prefill").unwrap_or(true) {
            extra_args.push("--enable-chunked-prefill".into());
        }
        if raw.get_bool("enable_prefix_caching").unwrap_or(true) {
            extra_args.push("--enable-prefix-caching".into());
        }
        // 小模型/冒烟模板可声明 enforce_eager: on 跳过 CUDA graph capture
        // 与 torch.compile 编译，显著压缩首次拉起耗时（0.6B 实测可省分钟级）。
        if raw.get_bool("enforce_eager").unwrap_or(false) {
            extra_args.push("--enforce-eager".into());
        }
        extra_args.push("--gpu-memory-utilization".into());
        extra_args.push(
            raw.get("gpu_memory_utilization")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "0.92".to_string()),
        );
        // 可选：把部分主权重卸载到主机内存（vLLM UVA 零拷贝）。
        // Qwen4-35B-A3B-FP8 的 20.5GB N-gram 表已由 vLLM 自动放锁页主机内存，
        // GPU 常驻权重仅 39.7GB，48GB 卡无需 cpu_offload_gb；保留该字段供
        // 用户自定义模板解决其它超显存权重场景。
        if let Some(offload) = raw
            .get("cpu_offload_gb")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && s.parse::<f64>().is_ok())
        {
            extra_args.push("--cpu-offload-gb".into());
            extra_args.push(offload);
        }
        // KV Cache 精度：Qwen4 的 10 个 QSA 层训练用 NVFP4 KV，SM89(Ada)/
        // SM90(Hopper) 上可回退 FP8 KV（2×RTX 4090 实测配方），避免 48GB
        // 卡因默认 KV 精度过高而 OOM。
        if let Some(dtype) = raw
            .get("kv_cache_dtype")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            extra_args.push("--kv-cache-dtype".into());
            extra_args.push(dtype);
        }
        // 稀疏注意力 indexer 的 KV 精度（点号形式，避免 JSON 值被 shell 拆分）。
        if let Some(dtype) = raw
            .get("attention_config_indexer_kv_dtype")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            extra_args.push("--attention-config.indexer_kv_dtype".into());
            extra_args.push(dtype);
        }
        if raw.get_bool("disable_flashinfer_autotune").unwrap_or(false) {
            extra_args.push("--disable-flashinfer-autotune".into());
        }
        if raw.get_bool("language_model_only").unwrap_or(false) {
            extra_args.push("--language-model-only".into());
        }
        if let Some(mode) = raw
            .get("tokenizer_mode")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            extra_args.push("--tokenizer-mode".into());
            extra_args.push(mode);
        }
        if raw.get_bool("trust_remote_code").unwrap_or(false) {
            extra_args.push("--trust-remote-code".into());
        }
        // RoPE 外推（YaRN / Linear）：原生上下文外推到 64K+（如 Qwen3-0.6B 32768→65536）。
        // vLLM 0.31.0 已移除 `--rope-scaling/--rope-scale/--yarn-orig-ctx` CLI 参数，
        // 统一改由 `--hf-overrides` 覆盖 HF config.json 的 rope_scaling 与
        // max_position_embeddings（后者必须与 --max-model-len 一致，否则 vLLM
        // 以 derived_max_model_len 拒绝启动）。
        if let Some(overrides) = hf_overrides_for_rope(raw) {
            extra_args.push("--hf-overrides".into());
            extra_args.push(overrides);
        }
        if raw.get_bool("enable_auto_tool_choice").unwrap_or(false) {
            extra_args.push("--enable-auto-tool-choice".into());
        }
        if let Some(p) = raw
            .get("tool_call_parser")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            extra_args.push("--tool-call-parser".into());
            extra_args.push(p);
        }
        if let Some(p) = raw
            .get("reasoning_parser")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            extra_args.push("--reasoning-parser".into());
            extra_args.push(p);
        }

        Ok(ModelDeploySpec {
            template_name: raw.name.clone(),
            engine: raw
                .get("engine")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            sha256: None, // 整仓库下载，无单文件哈希
            alias: raw
                .get("alias")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            image_id: raw
                .get("image_id")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            // 模型专属 vLLM 版本要求（如 Qwen4 MoE 需 >=0.36.0.dev0 nightly）
            engine_install_requirement: raw
                .get("vllm_requirement")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            model_file,
            download_url,
            aux_files: Vec::new(),
            context: raw.get_u32("context").unwrap_or(65536),
            gpu_layers: 99,
            batch: 8192,
            ubatch: 8192,
            threads: None,
            cache_k: "f16".into(),
            cache_v: "f16".into(),
            flash_attn: true,
            mmproj: None,
            draft_model: None,
            draft_gpu_layers: None,
            draft_n_max: None,
            draft_cache_k: None,
            draft_cache_v: None,
            spec_type: None,
            extra_args,
            // vLLM 资源预算由模板 `resource_*_bytes` 预编码，
            // 避免被 llama.cpp 显存公式误估。
            resource_vram_bytes: raw.get_u64("resource_vram_bytes"),
            resource_memory_bytes: raw.get_u64("resource_memory_bytes"),
            resource_disk_bytes: raw.get_u64("resource_disk_bytes"),
            model_params: parse_model_params(raw),
            gpu_profiles: parse_gpu_profiles(raw)?,
        })
    }
}

/* ============================================================ ComfyUI schema */

/// ComfyUI 扩散模型 schema（`engine: comfyui` 分发）。
///
/// `minimax-h3` 模板声明 `model_provisioning: engine_managed`：不设 `model:` /
/// `repository:`，权重与 18 插件全部由 `mangosteen-engine` 内嵌的已验证
/// `deploy-bundle.tar.gz` 自管，framework manifest 下载链路被插件短路。
/// 模板的 `h3_duration` / `h3_accept` 映射为 `--h3-duration N` / `--h3-accept`
/// 交给插件，实现 CLI `--duration` / `--accept` 的零结构体改动透传。
pub struct ComfyUISchema;

impl ModelTemplateSchema for ComfyUISchema {
    fn model_names(&self) -> &'static [&'static str] {
        &[
            "minimax-h3",
            "sdxl-base",
            "z-image-turbo",
            "qwen-image-edit-2511",
        ]
    }

    fn parse(&self, raw: &RawTemplate) -> MnResult<ModelDeploySpec> {
        let provisioning = raw.get("model_provisioning").unwrap_or("").trim();
        // 引擎自管模式：无 framework manifest 文件，占位值仅供台账字段非空。
        // `bundle_id` 缺省保持 `h3-replica-bundle`，保证 minimax-h3 零回归。
        let (model_file, download_url, aux_files) = if provisioning == "engine_managed" {
            let bundle = raw
                .get("comfyui_bundle")
                .unwrap_or("h3-replica-bundle")
                .trim()
                .to_string();
            (bundle, String::new(), Vec::new())
        } else {
            let model_file = require(raw, "model")?;
            let download_url = main_url(raw, &model_file)?;
            (model_file, download_url, Vec::new())
        };

        // ComfyUI 专属参数 → extra_args（端口/监听、bundle 分派与 H3 验收参数）
        let mut extra_args: Vec<String> = Vec::new();
        if let Some(port) = raw.get("comfyui_port") {
            extra_args.push("--comfyui-port".into());
            extra_args.push(port.trim().to_string());
        }
        if let Some(listen) = raw.get("comfyui_listen") {
            extra_args.push("--comfyui-listen".into());
            extra_args.push(listen.trim().to_string());
        }
        if let Some(bundle) = raw.get("comfyui_bundle") {
            extra_args.push("--comfyui-bundle".into());
            extra_args.push(bundle.trim().to_string());
        }
        if provisioning == "comfyui_shared" {
            extra_args.push("--comfyui-shared".into());
        }
        if let Some(duration) = raw.get("h3_duration") {
            extra_args.push("--h3-duration".into());
            extra_args.push(duration.trim().to_string());
        }
        if raw.get_bool("h3_accept").unwrap_or(false) {
            extra_args.push("--h3-accept".into());
        }

        Ok(ModelDeploySpec {
            template_name: raw.name.clone(),
            engine: raw
                .get("engine")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            sha256: raw
                .get("sha256")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            alias: raw
                .get("alias")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            // 优云智算专属系统镜像：ComfyUI 复刻必须使用预装 CUDA 13.2 +
            // PyTorch 2.13.0 的 compshareImage-1t1vuerl80np，而非平台默认
            // 镜像（默认镜像缺 torch，V0 门禁会失败）。与其他 schema 一致，
            // 模板 `image_id:` 经 CloudPlan.requested_image_id 传给驱动。
            image_id: raw
                .get("image_id")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            engine_install_requirement: None,
            model_file,
            download_url,
            aux_files,
            context: raw.get_u32("context").unwrap_or(4096),
            gpu_layers: 99,
            batch: 1,
            ubatch: 1,
            threads: None,
            cache_k: "f16".into(),
            cache_v: "f16".into(),
            flash_attn: raw.get_bool("flash_attn").unwrap_or(true),
            resource_vram_bytes: raw.get_u64("resource_vram_bytes"),
            resource_memory_bytes: raw.get_u64("resource_memory_bytes"),
            resource_disk_bytes: raw.get_u64("resource_disk_bytes"),
            mmproj: None,
            draft_model: None,
            draft_gpu_layers: None,
            draft_n_max: None,
            draft_cache_k: None,
            draft_cache_v: None,
            spec_type: None,
            extra_args,
            model_params: parse_model_params(raw),
            gpu_profiles: parse_gpu_profiles(raw)?,
        })
    }
}

/* ============================================================ AudioService schema */

/// 常驻音频服务 schema（`engine: audio-service` 分发）。
///
/// 与对话/扩散模型的差别：**服务形态由 `audio_task` 与 `audio_backend` 表达**
///（如 `asr/whisper`、`tts/kokoro`），两者作为 `extra_args` 透传给
/// `audio-service` 引擎插件；权重落位仍复用框架通用 `provision_shared_model`
///（`/model/ModelScope|HuggingFace|Sinapisai/<repo>`）与 `prepare_shared_model`，
/// 模板只声明 `source` / `repository` / `model` 与资源预算。
pub struct AudioServiceSchema;

impl ModelTemplateSchema for AudioServiceSchema {
    fn model_names(&self) -> &'static [&'static str] {
        &["whisper-large-v3-turbo", "kokoro-82m", "cosyvoice3-0.5b"]
    }

    fn parse(&self, raw: &RawTemplate) -> MnResult<ModelDeploySpec> {
        let model_file = require(raw, "model")?;
        let download_url = main_url(raw, &model_file)?;
        let mut extra_args: Vec<String> = Vec::new();
        for key in ["audio_task", "audio_backend"] {
            if let Some(v) = raw.get(key) {
                extra_args.push(format!("--{}", key.replace('_', "-")));
                extra_args.push(v.trim().to_string());
            }
        }
        if let Some(port) = raw.get("audio_port") {
            extra_args.push("--audio-port".into());
            extra_args.push(port.trim().to_string());
        }
        if let Some(bundle) = raw.get("audio_runtime_bundle") {
            extra_args.push("--audio-runtime-bundle".into());
            extra_args.push(bundle.trim().to_string());
        }
        if let Some(repo) = raw.get("repository") {
            extra_args.push("--audio-repo".into());
            extra_args.push(repo.trim().to_string());
        }

        Ok(ModelDeploySpec {
            template_name: raw.name.clone(),
            engine: raw
                .get("engine")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            sha256: raw
                .get("sha256")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            alias: raw
                .get("alias")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            image_id: raw
                .get("image_id")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            engine_install_requirement: None,
            model_file,
            download_url,
            aux_files: Vec::new(),
            context: raw.get_u32("context").unwrap_or(4096),
            gpu_layers: 99,
            batch: 1,
            ubatch: 1,
            threads: None,
            cache_k: "f16".into(),
            cache_v: "f16".into(),
            flash_attn: false,
            mmproj: None,
            draft_model: None,
            draft_gpu_layers: None,
            draft_n_max: None,
            draft_cache_k: None,
            draft_cache_v: None,
            spec_type: None,
            extra_args,
            resource_vram_bytes: raw.get_u64("resource_vram_bytes"),
            resource_memory_bytes: raw.get_u64("resource_memory_bytes"),
            resource_disk_bytes: raw.get_u64("resource_disk_bytes"),
            model_params: parse_model_params(raw),
            gpu_profiles: parse_gpu_profiles(raw)?,
        })
    }
}

/* -------------------------------------------------------------------- 工具 */

/// 从模板正文的 `model_params:` 嵌套段解析模型架构规格参数。
/// `parse_raw` 已支持一层嵌套，子键值均为字符串，这里手动 parse 数字类型。
fn parse_model_params(raw: &RawTemplate) -> ModelSpecParams {
    let nested = raw.nested.get("model_params");
    ModelSpecParams {
        params_b: nested
            .and_then(|m| m.get("params_b"))
            .and_then(|s| s.trim().parse::<f64>().ok()),
        n_layers: nested
            .and_then(|m| m.get("n_layers"))
            .and_then(|s| s.trim().parse::<u32>().ok()),
        n_heads: nested
            .and_then(|m| m.get("n_heads"))
            .and_then(|s| s.trim().parse::<u32>().ok()),
        n_kv_heads: nested
            .and_then(|m| m.get("n_kv_heads"))
            .and_then(|s| s.trim().parse::<u32>().ok()),
        embedding_dim: nested
            .and_then(|m| m.get("embedding_dim"))
            .and_then(|s| s.trim().parse::<u32>().ok()),
        vocab_size: nested
            .and_then(|m| m.get("vocab_size"))
            .and_then(|s| s.trim().parse::<u32>().ok()),
        native_context: nested
            .and_then(|m| m.get("native_context"))
            .and_then(|s| s.trim().parse::<u32>().ok()),
        file_size_bytes: nested
            .and_then(|m| m.get("file_size_bytes"))
            .and_then(|s| s.trim().parse::<u64>().ok()),
    }
}

fn require(raw: &RawTemplate, key: &str) -> MnResult<String> {
    raw.get(key)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            mangosteen_core::MnError::config(
                "config_template",
                format!("配置模板缺少必填字段 `{key}`（决定下载哪个模型文件）"),
            )
        })
}

/// 主模型下载地址：`source` + `repository` + 文件名。
///
/// 兼容两种写法：`source` 只给站点根（配合 `repository`），或直接给到
/// 仓库 URL（老模板）。
fn main_url(raw: &RawTemplate, file: &str) -> MnResult<String> {
    let src = raw
        .get("source")
        .map(|s| s.trim().trim_end_matches('/'))
        .filter(|s| !s.is_empty());
    let repo = raw
        .get("repository")
        .map(|s| s.trim().trim_end_matches('/'))
        .filter(|s| !s.is_empty());
    match (src, repo) {
        (Some(src), Some(repo)) => Ok(format!("{src}/{repo}/resolve/main/{file}")),
        (Some(src), None) => Ok(format!("{src}/resolve/main/{file}")),
        (None, Some(repo)) => Ok(format!("https://hf-mirror.com/{repo}/resolve/main/{file}")),
        (None, None) => Err(mangosteen_core::MnError::config(
            "config_template",
            "配置模板缺少 `source`（下载站点）；决定从哪下载模型",
        )),
    }
}

/// 同仓库下另一个文件的下载地址（辅助模型与主模型同目录）。
fn sibling_url(main_url: &str, file: &str) -> String {
    match main_url.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/{file}"),
        None => file.to_string(),
    }
}

/// 取一段文本的第一个 token（模板里 `文件名 (备注)` 的备注不参与逻辑）。
fn first_token(item: &str) -> Option<String> {
    let t = item.trim().trim_start_matches("- ").trim();
    let name = t.split_whitespace().next()?.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// 解析并解释模板：`(模型名, 正文)` → 部署规格。
///
/// 未注册的模型明确报错，并提示当前受支持的模型——猜一个默认规格去部署
/// 未知模型，只会产出「看起来成功、实际跑错权重」的结果。
///
/// schema 选择基于模板正文的 `engine:` / `framework:` 字段（`schema_for_text`），
/// 不再依赖静态 SCHEMAS 数组——新增模型文件即自动支持。
pub fn resolve(model: &str, text: &str) -> MnResult<ModelDeploySpec> {
    let schema = schema_for_text_with_model(model, text).ok_or_else(|| {
        mangosteen_core::MnError::config(
            "config_template",
            format!(
                "模型 `{model}` 暂不支持自定义配置模板（需要升级版本获得该模型的解析器）。\
                 当前支持：{}",
                supported_models().join("、")
            ),
        )
    })?;
    let raw = parse_raw(text)?;
    schema.parse(&raw)
}

/// 按模型名取内置默认（`default` 槽位）模板正文。
///
/// CLI 等不携带模板正文的调用方用它回落到与 UI 相同的下载源——
/// 内置模板里的 `source`/`repository` 是完整仓库路径，解析出的
/// `download_url` 才是真实可下载的地址。旧兼容路径「裸域名 + 文件名」
/// 拼接会产生 HuggingFace 上不存在的地址（缺少 `仓库/resolve/main/`），
/// 表现为下载 0 字节、停滞、部署失败——而同一模型走 UI 部署却成功，
/// 因为 UI 总是传模板正文。
pub fn builtin_default_template(model: &str) -> Option<&'static str> {
    BUILTIN_TEMPLATES
        .iter()
        .find(|(m, slot, _, _)| *m == model && *slot == "default")
        .map(|(_, _, _, text)| *text)
}
