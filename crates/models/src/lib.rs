//! # Mangosteen Models
//!
//! 内置大模型模板库——**与 `mangosteen-core` 平级的独立 crate**，专门承载
//! 「支持哪些模型、每个模型怎么部署」这份声明式知识。
//!
//! ## 为什么从 core 剥离
//!
//! 模板是**部署的唯一真源**：内置模板正文、下载文件名与 SHA256、GPU 自适应
//! 档位、模型规格参数都在这里。把模板留在 core 里，会让「新增一个模型」
//! 变成「改动框架基础 crate」——模型扩展与框架机制被强行绑在一起。
//!
//! 独立成 crate 后职责边界清晰：
//!
//! - `mangosteen-core`：跨层共享的领域类型、错误、配置模型（**不感知具体模型**）
//! - `mangosteen-models`：内置模型模板 + 模板解析 + 部署规格生成（**只做模型扩展**）
//! - 上层（orchestration / gateway / engine / cli）：只消费 [`ModelDeploySpec`]，
//!   不关心模板正文怎么写、schema 怎么选
//!
//! ## 新增内置模型（无需改框架代码）
//!
//! 在本 crate 的 `src/` 下新建 `<model_id>.rs`，实现以下常量契约：
//!
//! ```text
//! pub const MODEL_ID: &str = "模型标识（与 UI 下拉框 / API model 名一致）";
//! pub const SLOT: &str = "default 或变体槽位名";
//! pub const DISPLAY: &str = "展示名";
//! pub const TEMPLATE: &str = r#"模板正文（YAML 子集）"#;
//! pub const HASHES: &[(&str, &str)] = &[("文件名小写", "sha256")];
//! ```
//!
//! `build.rs` 会扫描该目录并自动生成 `BUILTIN_TEMPLATES` / `MODEL_HASHES` 聚合，
//! Cargo 重新编译即可让 `mangosteen deploy` 识别新模型——框架代码零改动。
//!
//! 模板正文里的 `engine:` / `framework:` 字段决定选择哪个 schema：
//!
//! | 声明 | 选中的 schema |
//! |------|--------------|
//! | `engine: vllm` | `Qwen4VllmSchema` |
//! | `engine: strata` | `QwenFlashNextSchema` |
//! | `speculative:` / `multimodal:` 嵌套 | `Qwen38Schema` |
//! | 其余（通用单文件 GGUF） | `SimpleGgufSchema` |
//!
//! 若新模型的数据形态确实不同于以上四类，再在本 crate 内新增 schema——
//! 这是模型层内部扩展，不触碰编排框架。

//! 部署配置模板：多态解析、索引与部署规格生成。
//!
//! 归属：**编排层 · 配置驱动**（模板是部署的唯一真源）。
//!
//! ## 为什么要多态，而不是所有模型共用一套字段解释
//!
//! 不同模型的部署形态差异很大：
//!
//! | 模型 | 需要的东西 |
//! |---|---|
//! | Qwen2.5-0.5B | 单个 GGUF，无辅助文件，无投机解码 |
//! | Qwen3.8-27B | 主模型 + mmproj（多模态投影）+ MTP draft（投机解码）+ 一组额外参数 |
//!
//! 用一套通用字段去解释所有模型，要么字段名互相污染（`draft_*` 对 0.5B
//! 毫无意义），要么新增模型时必须往同一个解析器里塞分支。正确做法是
//! **每个模型一个 schema 实现**，各自把模板正文解释成统一的
//! [`ModelDeploySpec`]，下游只消费这个中间表示。
//!
//! ## 模型维度受系统控制，模板内容受用户控制
//!
//! 新增**模型**只需在本 crate 的 `src/` 下新增一个模板文件；只有
//! 数据形态确实不同时才需要新增 schema（随版本升级发布）。同一模型下的
//! **模板内容**（仓库、文件名、上下文、量化方式等）完全由用户在设置页
//! 自定义，无需改代码。这条边界保证「用户能自由调参」同时「不会因为
//! 未知模型产生静默错配」——未注册的模型直接明确报错，而不是猜一个默认值。
//!
//! ## 为什么不用 YAML 库
//!
//! 项目依赖基线极简（serde/serde_json/toml/sha2）。模板只需要
//! `key: value`、一层缩进嵌套与 `- ` 列表，这里实现覆盖该子集的解析器；
//! 完整 YAML 结构不在模板约定范围内。

use std::collections::BTreeMap;

use mangosteen_core::MnResult;

/// 一层嵌套结构：父键 → 子键值对。
pub type Nested = BTreeMap<String, BTreeMap<String, String>>;

/* ==================================================================== 底层解析 */

/// 把模板正文解析成原始键值结构（不含模型语义）。
///
/// 这是所有 schema 共用的语法层：只认「键值/嵌套/列表」三种形态，
/// 不理解任何字段含义。字段怎么解释由各模型 schema 决定。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RawTemplate {
    /// 模板显示名（首行 `template:` 的值，如 `Uncensored`）
    pub name: String,
    /// 扁平键值对（`model`、`repository`、`context` 等）
    pub scalars: BTreeMap<String, String>,
    /// 一层嵌套（`speculative:`、`multimodal:`）
    pub nested: Nested,
    /// 顶层列表项（`auxiliary_models:` 下的 `- xxx`）
    pub lists: BTreeMap<String, Vec<String>>,
}

impl RawTemplate {
    /// 取标量值。
    pub fn get(&self, key: &str) -> Option<&str> {
        self.scalars.get(key).map(String::as_str)
    }

    /// 取嵌套值。
    pub fn get_nested(&self, parent: &str, key: &str) -> Option<&str> {
        self.nested
            .get(parent)
            .and_then(|m| m.get(key))
            .map(String::as_str)
    }

    /// 取列表。
    pub fn get_list(&self, key: &str) -> &[String] {
        self.lists.get(key).map(Vec::as_slice).unwrap_or(&[])
    }

    /// 取整数字段，解析失败按缺省处理（模板里的排版错误不该让部署崩掉）。
    pub fn get_u64(&self, key: &str) -> Option<u64> {
        self.get(key).and_then(|s| s.trim().parse::<u64>().ok())
    }

    /// 取 `u32`。
    pub fn get_u32(&self, key: &str) -> Option<u32> {
        self.get(key).and_then(|s| s.trim().parse::<u32>().ok())
    }

    /// 取布尔字段。`on`/`true`/`yes`/`1` 视为真。
    pub fn get_bool(&self, key: &str) -> Option<bool> {
        self.get(key).map(is_truthy)
    }
}

/// 布尔字面量判定（YAML 的 `on/off` 与常见写法都接受）。
pub fn is_truthy(v: &str) -> bool {
    matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "on" | "true" | "yes" | "1"
    )
}

/// 从模板正文读取 KV 实测校准系数 `kv_cache_factor`（`0 < f <= 1`），缺省 1.0。
///
/// 通用「全层标准 GQA」公式对稀疏/混合注意力模型会高估 KV 占用，
/// 模板可用该字段声明真机实测缩放系数，供显存估算与 GPU 档位判定使用。
pub fn kv_cache_factor(text: &str) -> f64 {
    parse_raw(text)
        .ok()
        .and_then(|raw| {
            raw.get("kv_cache_factor")
                .and_then(|s| s.trim().parse::<f64>().ok())
        })
        .filter(|f| f.is_finite() && *f > 0.0 && *f <= 1.0)
        .unwrap_or(1.0)
}

/// 按内置模型名取 KV 实测校准系数（无内置模板时返回 1.0）。
pub fn kv_cache_factor_for_model(model: &str) -> f64 {
    builtin_default_template(model)
        .map(kv_cache_factor)
        .unwrap_or(1.0)
}

/// 解析模板正文为原始结构。
///
/// 语法子集：
/// * `key: value`
/// * `parent:` 后接缩进 `  key: value`（只支持一层）
/// * `key:` 后接 `  - item`（列表）
/// * `#` 开头的注释行、空行；` #` 之后视为行尾注释
///
/// 任何一行既不匹配上述形式也非空/注释，**直接报错并带行号**——静默忽略
/// 写错的模板字段是最坏的行为：用户以为改了配置，实际没生效。
pub fn parse_raw(text: &str) -> MnResult<RawTemplate> {
    let mut out = RawTemplate::default();
    let mut parent: Option<String> = None;
    let mut parent_is_list = false;

    for (idx, raw) in text.lines().enumerate() {
        let line_no = idx + 1;
        // 行尾注释：只认 " #"，避免切断 URL 里的 #
        let line = match raw.find(" #") {
            Some(pos) => &raw[..pos],
            None => raw,
        };
        let trimmed_end = line.trim_end();
        if trimmed_end.trim().is_empty() {
            continue;
        }
        let indent = trimmed_end.len() - trimmed_end.trim_start().len();
        let content = trimmed_end.trim();

        if indent == 0 {
            if content.starts_with('#') {
                continue;
            }
            if content.starts_with("- ") {
                return Err(err(line_no, "列表项必须缩进挂在一个键下"));
            }
            let Some((k, v)) = content.split_once(':') else {
                return Err(err(line_no, "缺少 `:`"));
            };
            let key = k.trim().to_string();
            let value = v.trim().to_string();
            if key.is_empty() {
                return Err(err(line_no, "键名为空"));
            }
            if value.is_empty() {
                parent = Some(key);
                parent_is_list = false;
                continue;
            }
            parent = None;
            if key == "template" {
                out.name = value.clone();
            }
            // model: 支持多文件（主模型分片）——逗号分隔或列表值拼接。
            // 2026-11-23 用户裁决：分片（如 IQ2_XS 的 00001/00002）也是
            // 主模型的一部分，全部填在 model 字段，不再挪 auxiliary_models。
            // 多个值统一以 `,` 连接存储，解析层 split 成 Vec。
            out.scalars.insert(key, value);
            continue;
        }

        // 缩进注释行（任何嵌套段内）：跳过——与顶层 `#` 注释行为一致。
        // gpu_profiles 档位表需要注释说明每档的推导依据。
        if content.starts_with('#') {
            continue;
        }
        let Some(p) = parent.clone() else {
            return Err(err(line_no, "缩进内容没有对应的父键"));
        };
        if content.starts_with("- ") || content == "-" {
            parent_is_list = true;
            let item = content.trim_start_matches('-').trim().to_string();
            if !item.is_empty() {
                out.lists.entry(p).or_default().push(item);
            }
            continue;
        }
        if parent_is_list {
            return Err(err(line_no, "同一父键下不能混用列表与映射"));
        }
        let Some((k, v)) = content.split_once(':') else {
            return Err(err(line_no, "缩进项缺少 `:`"));
        };
        let key = k.trim().to_string();
        let value = v.trim().to_string();
        if key.is_empty() {
            return Err(err(line_no, "缩进项键名为空"));
        }
        out.nested.entry(p).or_default().insert(key, value);
    }

    if out.name.is_empty() {
        out.name = "default".to_string();
    }
    Ok(out)
}

fn err(line_no: usize, msg: &str) -> mangosteen_core::MnError {
    mangosteen_core::MnError::config(
        "config_template",
        format!("配置模板第 {line_no} 行解析失败：{msg}"),
    )
}

/* ============================================================== 统一部署规格 */

/// 一个辅助文件（mmproj / draft 等）的远端落位。
#[derive(Debug, Clone, PartialEq)]
pub struct AuxFile {
    /// 远端文件名（不含目录）
    pub file_name: String,
    /// 完整下载地址
    pub url: String,
    /// SHA256 校验值（来自内置哈希表 `templates/HASHES.md`，2026-11-23 用户裁决：
    /// 每个模型全部下载文件统一哈希管理）。None = 未知（跳过校验）。
    pub sha256: Option<String>,
    /// 是否为主模型必需分片（2026-11-23 用户裁决：分片也是主模型的一部分）。
    /// true = 下载失败阻断部署（如 IQ2_XS 的 00002 分片）；
    /// false = 可选辅助（mmproj / MTP draft），失败跳过不阻断。
    pub required: bool,
}

/// 模板内置的模型架构规格参数，用于去 GGUF 依赖的评估与节点选择。
/// 各字段来自模板正文的 `model_params:` 嵌套段，缺省为 None（走估算兜底）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelSpecParams {
    /// 参数量（十亿，如 0.5 / 27.0）
    pub params_b: Option<f64>,
    /// Transformer 层数
    pub n_layers: Option<u32>,
    /// 注意力头数
    pub n_heads: Option<u32>,
    /// KV 头数（GQA/MQA 时可能少于 n_heads）
    pub n_kv_heads: Option<u32>,
    /// 隐藏维度
    pub embedding_dim: Option<u32>,
    /// 词表大小
    pub vocab_size: Option<u32>,
    /// 原生上下文上限（token 数）
    pub native_context: Option<u32>,
    /// 模型文件大小（字节）
    pub file_size_bytes: Option<u64>,
}

/// 模板解释后的**统一部署规格**。
///
/// 下游（`build_cloud_plan`、下载、引擎启动）只消费这个结构，不必知道
/// 是哪个模型、模板里写了什么字段。新增模型只影响 schema 层。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelDeploySpec {
    /// 模板显示名（用于 UI，如 `Uncensored`）
    pub template_name: String,
    /// 推理引擎标识（模板 `engine:` 字段）。
    ///
    /// `None` = 由调用方回落全局配置 `local.engine`（默认 llama.cpp）。
    /// 模板显式声明（如 `engine: strata`）时优先于全局配置——同一台
    /// 机器上 llama.cpp 模型与 Strata 模型可以共存部署。
    pub engine: Option<String>,
    /// 主模型 SHA256 校验值（模板 `sha256:` 字段）。
    ///
    /// `Some` = 下载完成后远端 `sha256sum -c` 强校验（供应链防投毒）；
    /// `None` = 跳过校验（仅当模板未声明且非内置白名单时）。
    pub sha256: Option<String>,
    /// API 模型别名（模板 `alias:` 字段）。
    ///
    /// 模板驱动部署的默认 API 模型名（如 `qwen2.5-0.5b`），
    /// 让 curl 调用无需拼接量化后缀。优先级低于 CLI `--alias`。
    pub alias: Option<String>,
    /// 云端镜像 ID（模板 `image_id:` 字段）。
    ///
    /// vLLM 等引擎对运行环境有硬性要求（CUDA 版本 / 预装框架），
    /// 模板可声明专属镜像（如 `compshareImage-1t4y5aeosple`）。优先级：
    /// CLI `--image` > 模板 `image_id` > 配置 options.image_id >
    /// 驱动按 GPU 型号的默认镜像。`None` = 不覆写，走驱动默认链。
    pub image_id: Option<String>,
    /// 模型专属的引擎安装要求（模板 `vllm_requirement:` 字段，pip/uv 要求串）。
    ///
    /// 某些新架构模型（如 `qwen4-35b-a3b-fp8` 的 `qwen4_moe`）需要比
    /// 引擎默认最低版本更高的 vLLM（nightly / 预发布），而不应把全局
    /// `VLLM_MIN_VERSION` 抬高影响其它已验证模型。`None` = 走全局默认。
    pub engine_install_requirement: Option<String>,
    /// 主模型远端文件名
    pub model_file: String,
    /// 主模型完整下载地址
    pub download_url: String,
    /// 辅助文件（多模态投影、投机解码草稿等）
    pub aux_files: Vec<AuxFile>,
    /// 上下文长度
    pub context: u32,
    /// GPU 卸载层数
    pub gpu_layers: u32,
    /// 批大小
    pub batch: u32,
    /// 微批大小
    pub ubatch: u32,
    /// CPU 线程数（GPU 档位建议值，`--threads`）。
    /// None = 不指定，由调用方回落实例 CPU 核数 / 本地评估值。
    pub threads: Option<u32>,
    /// KV 缓存类型（K/V 分别给，转成引擎枚举由调用方做）
    pub cache_k: String,
    pub cache_v: String,
    /// 是否启用 flash attention
    pub flash_attn: bool,
    /// 多模态投影文件名（None 表示不启用多模态）
    pub mmproj: Option<String>,
    /// 投机解码草稿模型文件名（None 表示不启用）
    pub draft_model: Option<String>,
    /// 投机解码草稿模型层数
    pub draft_gpu_layers: Option<u32>,
    /// 投机解码最大草稿数
    pub draft_n_max: Option<u32>,
    /// 投机解码草稿模型 KV K 精度（`--spec-draft-type-k`）。
    /// None 时回落到 `cache_k`（主模型 KV 精度）。
    pub draft_cache_k: Option<String>,
    /// 投机解码草稿模型 KV V 精度（`--spec-draft-type-v`）。
    /// None 时回落到 `cache_v`。
    pub draft_cache_v: Option<String>,
    /// 投机解码类型（`--spec-type`，如 `draft-mtp`）。
    /// None 时由引擎适配器按 draft_model 是否存在决定。
    pub spec_type: Option<String>,
    /// 额外引擎参数（模板里无法归类的模型专属参数）
    pub extra_args: Vec<String>,
    /// 预编码的资源需求（内置模型）：显存/内存/磁盘字节数。
    ///
    /// ## 为什么内置模型要预编码
    ///
    /// 内置模型的「跑在哪、要多少资源」是**已知事实**，不是每次部署都要
    /// 重新推导的公式结果。预编码后：
    /// * 部署横幅、节点选择、资源约束判定读到的是**同一份数字**，
    ///   不会出现「横幅说 f16、引擎实际 q4_0」这类前后矛盾；
    /// * Strata 等引擎自管存储的模型（GGUF 在内存/磁盘而非显存）
    ///   不会被 llama.cpp 的显存公式误估；
    /// * 用户自定义模板不写这三个字段时为 `None`，回落到估算器。
    pub resource_vram_bytes: Option<u64>,
    pub resource_memory_bytes: Option<u64>,
    pub resource_disk_bytes: Option<u64>,
    /// 模板内置的模型架构规格参数（用于去 GGUF 依赖的评估）。
    /// 由三个 schema 从模板正文的 `model_params:` 嵌套段解析，缺省全 None。
    pub model_params: ModelSpecParams,
    /// GPU 自适应启动参数表（模板 `gpu_profiles:` 段）。
    ///
    /// 键 = 归一化 GPU 名（精确，如 `P40`）/ 显存档位（`12g`/`24g`/`32g`/
    /// `48g`/`80g`，向上取档）/ `default`（兜底）。值 = 空格分隔的
    /// `key=value` 覆盖项（context/parallel/kv/mtp/vision/cache_k/...）。
    /// 空表 = 不启用（老模板行为不变，apply 后 no-op）。
    pub gpu_profiles: GpuProfiles,
}

impl ModelDeploySpec {
    /// 按文件名找辅助文件的下载地址。
    pub fn aux_url(&self, file_name: &str) -> Option<&str> {
        self.aux_files
            .iter()
            .find(|a| a.file_name == file_name)
            .map(|a| a.url.as_str())
    }

    /// 解析模板声明的引擎字符串为枚举（`None` → 全局默认引擎）。
    ///
    /// 收敛到 core 层，避免编排层直接引用 `InferenceEngine::parse`
    /// 触发引擎字面量禁令（C3 架构守护）。
    pub fn parsed_engine(&self) -> Option<mangosteen_core::config::InferenceEngine> {
        self.engine
            .as_deref()
            .and_then(mangosteen_core::config::InferenceEngine::parse)
    }
}

/* ============================================================ GPU 自适应档位 */

/// `gpu_profiles:` 段：profile 键 → 参数覆盖。
///
/// 键 = 归一化 GPU 名（精确匹配，优先）/ 显存档位（`12g`/`24g`/`32g`/
/// `48g`/`80g`，向上取档）/ `default`（兜底）。profile 之间**不互相继承**：
/// 每档自含所需字段，未列字段由 [`apply_gpu_profile`] 沿用模板顶层值。
pub type GpuProfiles = BTreeMap<String, GpuProfileParams>;

/// 单个 GPU profile 的参数覆盖（`None` = 不覆盖，沿用模板顶层值）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GpuProfileParams {
    /// 上下文长度（Strata `--context` / llama.cpp `--ctx-size`）
    pub context: Option<u32>,
    /// 并发数（`--parallel`）
    pub parallel: Option<u32>,
    /// Strata KV 缓存精度（`--kv`，如 int8/q4_0）
    pub kv: Option<String>,
    /// llama.cpp KV K 精度（`cache_k`）
    pub cache_k: Option<String>,
    /// llama.cpp KV V 精度（`cache_v`）
    pub cache_v: Option<String>,
    /// Strata MTP 投机解码（`--mtp on`，false = 删除 flag）
    pub mtp: Option<bool>,
    /// Strata 视觉模态（`--vision on/off`）
    pub vision: Option<bool>,
    /// llama.cpp flash attention（`flash_attn`）
    pub flash_attn: Option<bool>,
    /// GPU 卸载层数（`gpu_layers`，llama.cpp）
    pub gpu_layers: Option<u32>,
    /// 批大小（`batch`，llama.cpp）
    pub batch: Option<u32>,
    /// 微批大小（`ubatch` → `--ubatch-size`）
    pub ubatch: Option<u32>,
    /// CPU 线程数（第二轮接入 LocalPlan::threads）
    pub threads: Option<u32>,
    /// 图像处理 token 上限（`--image-max-tokens`）
    pub image_max_tokens: Option<u32>,
    /// 多模态批 token 上限（`--mtmd-batch-max-tokens`）
    pub mtmd_batch_max_tokens: Option<u32>,
    /// KV 缓存复用（`--cache-reuse`）
    pub cache_reuse: Option<u32>,
}

impl GpuProfileParams {
    /// 解析一行 profile 体：空格分隔的 `key=value`。
    ///
    /// 未知 key / 坏整数 / 缺 `=` 一律报错（带 profile 名）——静默忽略
    /// 写错的档位字段与 parse_raw 的设计哲学相悖。
    fn parse_body(profile: &str, body: &str) -> MnResult<Self> {
        let mut out = Self::default();
        for token in body.split_whitespace() {
            let Some((k, v)) = token.split_once('=') else {
                return Err(profile_err(profile, &format!("`{token}` 缺少 `=`")));
            };
            let v = v.trim();
            if v.is_empty() {
                return Err(profile_err(profile, &format!("`{k}` 的值为空")));
            }
            match k {
                "context" => out.context = Some(parse_int(profile, k, v)?),
                "parallel" => out.parallel = Some(parse_int(profile, k, v)?),
                "gpu_layers" => out.gpu_layers = Some(parse_int(profile, k, v)?),
                "batch" => out.batch = Some(parse_int(profile, k, v)?),
                "ubatch" => out.ubatch = Some(parse_int(profile, k, v)?),
                "threads" => out.threads = Some(parse_int(profile, k, v)?),
                "image_max_tokens" => out.image_max_tokens = Some(parse_int(profile, k, v)?),
                "mtmd_batch_max_tokens" => {
                    out.mtmd_batch_max_tokens = Some(parse_int(profile, k, v)?)
                }
                "cache_reuse" => out.cache_reuse = Some(parse_int(profile, k, v)?),
                "kv" => out.kv = Some(v.to_string()),
                "cache_k" => out.cache_k = Some(v.to_string()),
                "cache_v" => out.cache_v = Some(v.to_string()),
                "mtp" => out.mtp = Some(is_truthy(v)),
                "vision" => out.vision = Some(is_truthy(v)),
                "flash_attn" => out.flash_attn = Some(is_truthy(v)),
                other => {
                    return Err(profile_err(
                        profile,
                        &format!("未知字段 `{other}`（可用：context/parallel/kv/mtp/vision/cache_k/cache_v/flash_attn/gpu_layers/batch/ubatch/threads/image_max_tokens/mtmd_batch_max_tokens/cache_reuse）"),
                    ));
                }
            }
        }
        Ok(out)
    }
}

fn parse_int(profile: &str, key: &str, v: &str) -> MnResult<u32> {
    v.trim()
        .parse::<u32>()
        .map_err(|_| profile_err(profile, &format!("`{key}={v}` 不是合法正整数")))
}

fn profile_err(profile: &str, msg: &str) -> mangosteen_core::MnError {
    mangosteen_core::MnError::config(
        "config_template",
        format!("配置模板 gpu_profiles 段 `{profile}` 解析失败：{msg}"),
    )
}

/// 解析模板正文的 `gpu_profiles:` 嵌套段。无该段 → 空表（不启用）。
pub fn parse_gpu_profiles(raw: &RawTemplate) -> MnResult<GpuProfiles> {
    let Some(section) = raw.nested.get("gpu_profiles") else {
        return Ok(GpuProfiles::new());
    };
    let mut out = GpuProfiles::new();
    for (profile, body) in section {
        out.insert(
            profile.clone(),
            GpuProfileParams::parse_body(profile, body)?,
        );
    }
    Ok(out)
}

/// GPU 型号归一化（与 provider::compshare::mapping::normalize_gpu_model 同规则）。
///
/// core 不得依赖 provider（C5 架构守护），故复制这 ~20 行规则：
/// 纯数字/带 `_` 后缀补 `RTX ` 前缀且 `_`→`-`；RTX/GTX 前缀保留并规范
/// 空格；其余（A100/H20/V100S/P40 等）大写原样。
pub fn normalize_gpu_name(code: &str) -> String {
    let c = code.trim();
    if c.is_empty() {
        return "unknown".to_string();
    }
    let upper = c.to_ascii_uppercase();
    // 纯数字开头（"4090" / "4090_48G"）：补 RTX 前缀，`_`→`-`
    if c.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
        return format!("RTX {}", c.replace('_', "-").to_ascii_uppercase());
    }
    if upper.starts_with("RTX") || upper.starts_with("GTX") {
        let rest = c[3..].trim();
        return format!("{} {}", &upper[..3], rest.to_ascii_uppercase());
    }
    upper
}

/// 显存档位（向上取档）：≤12→12g，≤24→24g，≤32→32g，≤48→48g，≥49→80g。
///
/// 厂商 `gb_to_bytes` 按 GiB 计（1024³），边界精确：3080Ti 12 GiB→12g，
/// P40 24 GiB→24g，V100S 32 GiB→32g，4090-48G 48 GiB→48g，A800 80 GiB→80g。
fn vram_tier(vram_bytes: u64) -> &'static str {
    let gib = vram_bytes / (1024 * 1024 * 1024);
    match gib {
        0..=12 => "12g",
        13..=24 => "24g",
        25..=32 => "32g",
        33..=48 => "48g",
        _ => "80g",
    }
}

/// 选择 GPU profile：精确归一化名 → 显存档位 → default，首命中即返回。
///
/// 未命中且 vram 为 None（或 profiles 无 default）→ 全 None 的空覆盖
/// （apply 后 no-op，行为等同不启用档位表）。
pub fn select_gpu_profile(
    gpu_model: &str,
    vram_bytes: Option<u64>,
    profiles: &GpuProfiles,
) -> GpuProfileParams {
    let normalized = normalize_gpu_name(gpu_model);
    if let Some(p) = profiles.get(&normalized) {
        return p.clone();
    }
    if let Some(tier) = vram_bytes.map(vram_tier) {
        if let Some(p) = profiles.get(tier) {
            return p.clone();
        }
    }
    profiles.get("default").cloned().unwrap_or_default()
}

/// 把 profile 覆盖叠加到部署规格上（返回新 spec，不改入参）。
///
/// 两层覆盖：
/// 1. 字段层：`batch/ubatch/cache_k/cache_v/flash_attn/gpu_layers`
///    为 `Some` 时覆盖 spec 同名字段。**`context` 例外**：所有引擎统一以
///    模型模板声明的 `context` 为唯一真相源，GPU 档位不得覆盖（含 Strata
///    的 `--context` flag），避免模板顶层 `context` 与 `gpu_profiles`
///    冲突时被静默降档（如 `qwen4_35b_a3b_fp8.rs` 的 128K 被旧档位降回 64K）。
/// 2. extra_args 层（**按 flag 名替换**）：对每个被 profile 设置的 flag
///    先删旧值再追加新值；未提到的 flag（`--family`/`--model`/`--jinja`/
///    `--metrics`/`--spec-draft-n-max` 等）原样保留。flag 按引擎分流
///    （`spec.parsed_engine()`）：Strata 用 `--kv/--mtp/--vision/--parallel`，
///    其余引擎用 `--parallel/--ubatch-size/--image-max-tokens/
///    --mtmd-batch-max-tokens/--cache-reuse`，防跨引擎 flag 污染。
pub fn apply_gpu_profile(spec: &ModelDeploySpec, profile: &GpuProfileParams) -> ModelDeploySpec {
    let mut out = spec.clone();
    if let Some(v) = profile.batch {
        out.batch = v;
    }
    if let Some(v) = profile.ubatch {
        out.ubatch = v;
    }
    if let Some(v) = profile.gpu_layers {
        out.gpu_layers = v;
    }
    if let Some(v) = profile.threads {
        out.threads = Some(v);
    }
    if let Some(v) = profile.flash_attn {
        out.flash_attn = v;
    }
    if let Some(v) = profile.cache_k.as_deref() {
        out.cache_k = v.to_string();
    }
    if let Some(v) = profile.cache_v.as_deref() {
        out.cache_v = v.to_string();
    }
    // extra_args 按 flag 名替换
    let is_strata = spec.parsed_engine() == Some(mangosteen_core::config::InferenceEngine::Strata);
    if is_strata {
        replace_flag(&mut out.extra_args, "--kv", profile.kv.clone());
        // --mtp：false = 删除 flag；true = --mtp on
        match profile.mtp {
            Some(false) => remove_flag(&mut out.extra_args, "--mtp"),
            Some(true) => replace_flag(&mut out.extra_args, "--mtp", Some("on".into())),
            None => {}
        }
        replace_flag(
            &mut out.extra_args,
            "--vision",
            profile
                .vision
                .map(|v| if v { "on" } else { "off" }.to_string()),
        );
        replace_flag(
            &mut out.extra_args,
            "--parallel",
            profile.parallel.map(|v| v.to_string()),
        );
    } else {
        replace_flag(
            &mut out.extra_args,
            "--parallel",
            profile.parallel.map(|v| v.to_string()),
        );
        replace_flag(
            &mut out.extra_args,
            "--ubatch-size",
            profile.ubatch.map(|v| v.to_string()),
        );
        replace_flag(
            &mut out.extra_args,
            "--image-max-tokens",
            profile.image_max_tokens.map(|v| v.to_string()),
        );
        replace_flag(
            &mut out.extra_args,
            "--mtmd-batch-max-tokens",
            profile.mtmd_batch_max_tokens.map(|v| v.to_string()),
        );
        replace_flag(
            &mut out.extra_args,
            "--cache-reuse",
            profile.cache_reuse.map(|v| v.to_string()),
        );
    }
    out
}

/// 删除 flag 及其后随值（flag 在末尾则只删 flag）。
fn remove_flag(args: &mut Vec<String>, flag: &str) {
    let mut i = 0;
    while i < args.len() {
        if args[i] == flag {
            args.remove(i);
            // 删除紧随的值（若存在且不是另一个 flag）
            if i < args.len() && !args[i].starts_with("--") {
                args.remove(i);
            }
        } else {
            i += 1;
        }
    }
}

/// 按 flag 名替换：`Some(v)` = 删旧值追加新值；`None` = 不动。
fn replace_flag(args: &mut Vec<String>, flag: &str, value: Option<String>) {
    let Some(v) = value else { return };
    remove_flag(args, flag);
    args.push(flag.to_string());
    args.push(v);
}

/// 上下文自动扩展档位（64K 保底，算力足够自动扩至 128K / 256K）。
pub const CONTEXT_TIERS: &[u32] = &[65_536, 131_072, 262_144];

/// 基于 GPU 显存动态选择最大可承载上下文（最低 64K）。
///
/// 语义：模板声明的 `base_context`（≥65536）为下限；按 `base_vram_at_64k`
/// 与 `weight_vram` 拆出 KV 预算，并随上下文线性外推，仅当
/// `weight_vram + kv_at_base * (ctx / base_context) ≤ available_vram` 时升档。
/// `native_context` 存在时允许 YaRN 最多 2× 外推（不超过 256K），
/// 避免把 32K 原生模型强推到 256K；`available_vram` 应已扣除运行时安全系数。
pub fn auto_context_tier(
    base_context: u32,
    base_vram_at_64k: u64,
    weight_vram: u64,
    native_context: Option<u32>,
    available_vram: u64,
) -> u32 {
    let floor = base_context.max(CONTEXT_TIERS[0]);
    let ceiling = native_context
        .map(|n| (n as u64).saturating_mul(2))
        .unwrap_or(CONTEXT_TIERS[CONTEXT_TIERS.len() - 1] as u64)
        .min(CONTEXT_TIERS[CONTEXT_TIERS.len() - 1] as u64) as u32;
    let kv_at_base = base_vram_at_64k.saturating_sub(weight_vram);
    let mut chosen = floor;
    for &tier in CONTEXT_TIERS.iter().rev() {
        if tier < floor || tier > ceiling {
            continue;
        }
        let scale = (tier as u64).div_ceil(base_context as u64);
        let need = weight_vram.saturating_add(kv_at_base.saturating_mul(scale));
        if need <= available_vram {
            chosen = tier;
            break;
        }
    }
    chosen
}

/// GPU 感知的模板解析：resolve + select_gpu_profile + apply_gpu_profile。
///
/// 第二轮接线入口（`apply_selection` 后、`cloud_launch_config` 前调用）：
/// 按已选实例的 GPU 型号与显存档位产出最终部署规格。
pub fn resolve_for_gpu(
    model: &str,
    text: &str,
    gpu_model: &str,
    vram_bytes: Option<u64>,
) -> MnResult<ModelDeploySpec> {
    let spec = resolve(model, text)?;
    let profile = select_gpu_profile(gpu_model, vram_bytes, &spec.gpu_profiles);
    Ok(apply_gpu_profile(&spec, &profile))
}

/// 判定「GPU 档位能否支撑原始默认配置」：默认配置的显存需求 ≤ GPU 可用显存。
///
/// 语义：`true` → 保留默认配置（不应用档位覆盖，给用户原始模板参数）；
/// `false` → 默认配置放不下，应用 GPU 自适应档位。
///
/// 显存口径（权重 + KV）由调用方用 `estimate::gpu_vram_requirement` 计算，
/// 本函数只做比较，便于单测与复用。
pub fn default_config_fits_vram(default_vram_bytes: u64, gpu_vram_bytes: u64) -> bool {
    default_vram_bytes <= gpu_vram_bytes
}

mod model_schema;
pub use model_schema::*;
#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;

/* ============================================================== 内置模板聚合（build.rs 自动扫描） */

// build.rs 扫描 src/*.rs（排除 lib.rs），在编译期生成：
//   pub mod <model>; 声明
//   BUILTIN_TEMPLATES 聚合索引
//   MODEL_HASHES 哈希表聚合
// 新增模型 = 新建 src/<model>.rs → cargo 自动发现，lib.rs 零改动。
include!(concat!(env!("OUT_DIR"), "/models.rs"));

/// 内置模型文件 SHA256 哈希表（每个模型的**全部**下载文件统一登记）。
///
/// 查询键为 `(模型ID, URL 文件名小写)` 二元组——**必须带模型维度**：
/// 不同模型的辅助文件可能同名（如 `mmproj-bf16.gguf` 在多个仓库存在
/// 但内容不同），只按文件名查会误配哈希导致误删/误拒。
///
/// 哈希数据归属各模型独立文件（`src/<model>.rs` 的 `HASHES` 常量），
/// 本函数只做聚合查询，不持有任何哈希数据。
pub fn builtin_file_sha256(model_id: &str, url_filename_lower: &str) -> Option<String> {
    let id = model_id.trim().to_lowercase();
    // 1. 精确匹配 (model_id, file_name)：mmproj-bf16.gguf 等同名文件按模型消歧
    for &(mid, hashes) in MODEL_HASHES {
        if mid == id {
            for &(name, sha) in hashes {
                if url_filename_lower.contains(name) {
                    return Some(sha.to_string());
                }
            }
        }
    }
    // 2. 回落全局匹配（model_id 未知 / 旧台账 / 直连下载）
    for &(_, hashes) in MODEL_HASHES {
        for &(name, sha) in hashes {
            if url_filename_lower.contains(name) {
                return Some(sha.to_string());
            }
        }
    }
    None
}
