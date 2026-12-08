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
/// 1. 字段层：`context/batch/ubatch/cache_k/cache_v/flash_attn/gpu_layers`
///    为 `Some` 时覆盖 spec 同名字段。
/// 2. extra_args 层（**按 flag 名替换**）：对每个被 profile 设置的 flag
///    先删旧值再追加新值；未提到的 flag（`--family`/`--model`/`--jinja`/
///    `--metrics`/`--spec-draft-n-max` 等）原样保留。flag 按引擎分流
///    （`spec.parsed_engine()`）：Strata 用 `--context/--kv/--mtp/--vision/
///    --parallel`，其余引擎用 `--parallel/--ubatch-size/--image-max-tokens/
///    --mtmd-batch-max-tokens/--cache-reuse`，防跨引擎 flag 污染。
pub fn apply_gpu_profile(spec: &ModelDeploySpec, profile: &GpuProfileParams) -> ModelDeploySpec {
    let mut out = spec.clone();
    if let Some(v) = profile.context {
        out.context = v;
    }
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
        replace_flag(
            &mut out.extra_args,
            "--context",
            profile.context.map(|v| v.to_string()),
        );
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
        extra_args.push("--gpu-memory-utilization".into());
        extra_args.push(
            raw.get("gpu_memory_utilization")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "0.92".to_string()),
        );
        if raw.get_bool("trust_remote_code").unwrap_or(false) {
            extra_args.push("--trust-remote-code".into());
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
            // vLLM FP8 资源预算由模板预编码（显存 48GB / 内存 32GB N-gram
            // 锁页 / 磁盘 120GB），避免被 llama.cpp 显存公式误估。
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 内置 uncensored 模板的**真实正文**。
    ///
    /// 绝不在这里复制一份硬编码副本：曾经那样做，结果源码里的模板换了
    /// 仓库/文件名，测试仍然对着旧副本断言并全部通过——测试成了「自我
    /// 确认」，完全掩盖了改动。模板只能有一个真源（`BUILTIN_TEMPLATES`），
    /// 测试也从那里取。
    fn uncensored() -> &'static str {
        BUILTIN_TEMPLATES
            .iter()
            .find(|(m, s, _, _)| *m == "qwen3.8-27b-uncensored" && *s == "default")
            .map(|(_, _, _, t)| *t)
            .expect("内置模板必须包含 qwen3.8-27b-uncensored/default")
    }

    /// 一段**专供解析器语法测试**的合成正文：带嵌套与列表，不参与业务断言。
    ///
    /// 与内置模板解耦——它测的是「解析器能否理解这种结构」，而不是
    /// 「我们的模板长什么样」。后者必须由真实模板来断言。
    const SYNTHETIC_NESTED: &str = r#"template: Synthetic
model_id: qwen3.8-27b
repository: example/synthetic-GGUF
model: synthetic-Q4_K_M.gguf
auxiliary_models:
  - mmproj-synthetic-F16.gguf (多模态投影)
context: 8192
gpu_layers: 99
speculative:
  type: draft-mtp
  draft_n_max: 2
multimodal:
  mmproj: mmproj-synthetic-F16.gguf"#;

    /* ---- 语法层 ---- */

    #[test]
    fn parses_nested_and_lists() {
        let t = parse_raw(SYNTHETIC_NESTED).unwrap();
        assert_eq!(t.name, "Synthetic");
        assert_eq!(t.get_nested("speculative", "type"), Some("draft-mtp"));
        assert_eq!(t.get_list("auxiliary_models").len(), 1);
        assert_eq!(t.get_u64("context"), Some(8192));
    }

    #[test]
    fn malformed_line_reports_line_number() {
        let e = parse_raw("template: X\nno colon here\n").unwrap_err();
        assert!(e.to_string().contains("第 2 行"), "{e}");
    }

    #[test]
    fn url_hash_not_treated_as_comment() {
        let t = parse_raw("template: X\nsource: https://h/a#f\n").unwrap();
        assert_eq!(t.get("source"), Some("https://h/a#f"));
    }

    /* ---- 多态：同一正文，不同模型解释不同 ---- */

    #[test]
    fn qwen38_schema_extracts_multimodal_and_draft() {
        let spec = resolve("qwen3.8-27b-uncensored", uncensored()).unwrap();
        assert_eq!(spec.template_name, "default");
        assert_eq!(spec.model_file, "Qwen3.8-27B-Uncensored-Q4_K_M.gguf");
        // 下载地址必须来自模板 repository，而不是硬编码
        assert!(
            spec.download_url
                .contains("JonathanColetti/Qwen3.8-27B-Uncensored-GGUF"),
            "下载地址应来自模板 repository：{}",
            spec.download_url
        );
        assert!(
            !spec.download_url.contains("unsloth"),
            "绝不能回落到默认仓库"
        );
        // 融合版主权重已内嵌 MTP，模板只声明投影器一个辅助文件
        assert_eq!(spec.aux_files.len(), 1);
        assert_eq!(
            spec.mmproj.as_deref(),
            Some("mmproj-Qwen3.8-27B-Uncensored-F16.gguf")
        );
        // **不使用外置草稿模型**：仓库的 fused 文件自带 MTP 头
        assert!(
            spec.draft_model.is_none(),
            "uncensored 不应声明外置草稿：{:?}",
            spec.draft_model
        );
        assert_eq!(spec.draft_n_max, Some(2));
        assert_eq!(spec.context, 65536);
        assert_eq!(spec.cache_k, "q8_0");
        assert_eq!(spec.cache_v, "q8_0");
        // 模板里的 parallel / image_max_tokens 转成额外参数
        assert!(spec.extra_args.contains(&"--parallel".to_string()));
        assert!(spec.extra_args.contains(&"--spec-draft-n-max".to_string()));
        assert!(spec.extra_args.contains(&"--ubatch-size".to_string()));
        assert!(spec.extra_args.contains(&"--cache-reuse".to_string()));
        assert!(spec.extra_args.contains(&"--jinja".to_string()));
        assert!(spec.extra_args.contains(&"--metrics".to_string()));
    }

    /// 同一个模型换模板正文，产出完全不同的部署规格——这正是用户要的能力。
    #[test]
    fn same_model_different_template_yields_different_spec() {
        let a = resolve("qwen3.8-27b-uncensored", uncensored()).unwrap();
        let b = resolve(
            "qwen3.8-27b",
            "template: default\nsource: https://hf-mirror.com/\n\
             repository: unsloth/Qwen3.8-27B-GGUF\nmodel: Qwen3.8-27B-UD-Q4_K_M.gguf\n\
             context: 32768\n",
        )
        .unwrap();
        assert_ne!(a.model_file, b.model_file);
        assert_ne!(a.download_url, b.download_url);
        assert_ne!(a.context, b.context);
    }

    /// uncensored 是独立 model_id（`qwen3.8-27b-uncensored`），与
    /// `qwen3.8-27b` 是两个不同模型；测试改用真实的 model_id 调用 resolve，
    /// 验证「独立模型 + default 槽位」这条路径也能产出正确规格。
    #[test]
    fn uncensored_independent_model_id() {
        let spec = resolve("qwen3.8-27b-uncensored", uncensored()).unwrap();
        assert_eq!(spec.model_file, "Qwen3.8-27B-Uncensored-Q4_K_M.gguf");
        assert_eq!(spec.template_name, "default");
    }

    #[test]
    fn unknown_model_is_rejected_explicitly() {
        // resolve 现在基于模板正文的 engine/framework 字段选 schema，
        // 不再按模型名匹配 SCHEMAS 数组。用 llama-99 的名字 + 一个没有
        // engine/framework 声明的正文（无法匹配任何 schema）来测「暂不支持」。
        let e = resolve("llama-99", "template: X\ncontext: 8192\n").unwrap_err();
        let msg = e.to_string();
        assert!(
            msg.contains("暂不支持") || msg.contains("config_template"),
            "{msg}"
        );
    }

    #[test]
    fn missing_model_field_is_reported() {
        let e = resolve("qwen3.8-27b", "template: X\nsource: https://h/\n").unwrap_err();
        assert!(e.to_string().contains("缺少必填字段 `model`"), "{e}");
    }

    #[test]
    fn missing_source_is_reported() {
        let e = resolve("qwen3.8-27b", "template: X\nmodel: a.gguf\n").unwrap_err();
        assert!(e.to_string().contains("缺少 `source`"), "{e}");
    }

    #[test]
    fn aux_url_points_to_same_repo() {
        let spec = resolve("qwen3.8-27b-uncensored", uncensored()).unwrap();
        let url = spec
            .aux_url("mmproj-Qwen3.8-27B-Uncensored-F16.gguf")
            .expect("投影器必须在辅助清单里");
        // 辅助文件必须与主权重同仓库：跨仓库拼 URL 必然 404
        assert!(
            url.starts_with(
                "https://hf-mirror.com/JonathanColetti/Qwen3.8-27B-Uncensored-GGUF/resolve/main/"
            ),
            "辅助文件应跟随模板 repository：{url}"
        );
    }

    /// 内置模板的内容必须与「用户实际会部署的东西」一致。
    ///
    /// 这条测试守的是「测试自己维护模板副本」这个反模式：曾经测试里
    /// 硬编码了一份旧模板，源码换成新仓库后测试依旧全绿，把改动掩盖了。
    /// 现在断言直接从 `BUILTIN_TEMPLATES` 取正文，任何字段漂移都会红。
    #[test]
    fn builtin_uncensored_points_at_current_repo() {
        let spec = resolve("qwen3.8-27b-uncensored", uncensored()).unwrap();
        assert_eq!(spec.model_file, "Qwen3.8-27B-Uncensored-Q4_K_M.gguf");
        assert!(
            spec.download_url.contains("JonathanColetti"),
            "内置模板必须指向当前仓库：{}",
            spec.download_url
        );
        assert!(
            !spec.download_url.contains("HauhauCS"),
            "不应残留旧仓库引用：{}",
            spec.download_url
        );
    }

    #[test]
    fn all_registered_schemas_have_unique_model_names() {
        let mut seen = std::collections::HashSet::new();
        for name in supported_models() {
            assert!(
                seen.insert(name.to_ascii_lowercase()),
                "模型名重复注册：{name}"
            );
        }
    }

    /* ---- 任务 1：SHA256 供应链校验 ---- */

    /// Strata 模板声明 sha256 字段，解析后必须落入 ModelDeploySpec.sha256。
    #[test]
    fn strata_template_parses_sha256() {
        const STRATA_TEMPLATE: &str = r#"template: default
model_id: qwen3.8-flash-next-125b
engine: strata
source: https://hf-mirror.com/ISTA-DASLab/Qwen3.8-Flash-Next-GSQ-RCO-GGUF
framework: strata
binary: strata
model: IQ2_XS/Qwen3.8-Flash-Next-GSQ-RCO-IQ2_XS-00001-of-00002.gguf
sha256: d1a8e2ca57f818f5e9523badb73242e8c4444e27860931d0a391fcbb83e9f195
family: qwen
model_quant: iq2_xs
context: 65536"#;
        let spec = resolve("qwen3.8-flash-next-125b", STRATA_TEMPLATE).unwrap();
        assert_eq!(
            spec.sha256.as_deref(),
            Some("d1a8e2ca57f818f5e9523badb73242e8c4444e27860931d0a391fcbb83e9f195"),
            "sha256 字段必须被解析出来：{:?}",
            spec.sha256
        );
    }

    /// Strata 模板未填 sha256 时，sha256 为 None（不强制，只是告警）。
    #[test]
    fn strata_template_sha256_optional() {
        const STRATA_TEMPLATE: &str = r#"template: default
model_id: qwen3.8-flash-next-125b
engine: strata
source: https://hf-mirror.com/ISTA-DASLab/Qwen3.8-Flash-Next-GSQ-RCO-GGUF
framework: strata
binary: strata
model: IQ2_XS/Qwen3.8-Flash-Next-GSQ-RCO-IQ2_XS-00001-of-00002.gguf
family: qwen
model_quant: iq2_xs
context: 65536"#;
        let spec = resolve("qwen3.8-flash-next-125b", STRATA_TEMPLATE).unwrap();
        assert!(
            spec.sha256.is_none(),
            "未配置 sha256 时应为 None：{:?}",
            spec.sha256
        );
    }

    /* ---- 任务 2：Strata CLI 参数对齐 ---- */

    /// Strata 模板的 extra_args 只能包含官方支持的 flag：
    /// --family / --model / --vision / --context / --kv / --mtp / --parallel。
    /// 绝不能出现 llama.cpp 专属的 --flash_attn / --batch / --ubatch /
    /// --gpu-layers（cache_k/cache_v 也是 llama.cpp 专属，不传）。
    /// （--yes / --no-tui / --data-dir / --host / --port 由插件 start 追加，
    /// 不在 schema extra_args 范围内。）
    #[test]
    fn strata_template_extra_args_only_valid_flags() {
        const STRATA_TEMPLATE: &str = r#"template: default
model_id: qwen3.8-flash-next-125b
engine: strata
source: https://hf-mirror.com/ISTA-DASLab/Qwen3.8-Flash-Next-GSQ-RCO-GGUF
framework: strata
binary: strata
model: IQ2_XS/Qwen3.8-Flash-Next-GSQ-RCO-IQ2_XS-00001-of-00002.gguf
family: qwen
model_quant: iq2_xs
context: 65536
vision: on
kv: int8
mtp: on
parallel: 2"#;
        let spec = resolve("qwen3.8-flash-next-125b", STRATA_TEMPLATE).unwrap();

        // 必须包含合法 flag
        assert!(
            spec.extra_args.contains(&"--family".to_string()),
            "必须包含 --family：{:?}",
            spec.extra_args
        );
        assert!(
            spec.extra_args.contains(&"--model".to_string()),
            "必须包含 --model：{:?}",
            spec.extra_args
        );
        assert!(
            spec.extra_args.contains(&"--context".to_string()),
            "必须包含 --context：{:?}",
            spec.extra_args
        );
        assert!(
            spec.extra_args.contains(&"--vision".to_string()),
            "必须包含 --vision：{:?}",
            spec.extra_args
        );
        // 本轮新增：--kv / --mtp / --parallel 必须被映射
        assert!(
            spec.extra_args.contains(&"--kv".to_string()),
            "必须包含 --kv：{:?}",
            spec.extra_args
        );
        assert!(
            spec.extra_args.contains(&"--mtp".to_string()),
            "必须包含 --mtp：{:?}",
            spec.extra_args
        );
        assert!(
            spec.extra_args.contains(&"--parallel".to_string()),
            "必须包含 --parallel：{:?}",
            spec.extra_args
        );

        // 绝不能包含 llama.cpp 专属 flag
        for bad in [
            "--flash-attn",
            "--flash_attn",
            "--batch",
            "--ubatch",
            "--gpu-layers",
        ] {
            assert!(
                !spec.extra_args.iter().any(|a| a == bad),
                "Strata extra_args 不得包含 {bad}：{:?}",
                spec.extra_args
            );
        }
    }

    /// Strata 模板不传 extra_args 时也能正常解析（兜底 family/qwen）。
    #[test]
    fn strata_template_extra_args_empty_ok() {
        const STRATA_TEMPLATE: &str = r#"template: default
model_id: qwen3.8-flash-next-125b
engine: strata
source: https://hf-mirror.com/ISTA-DASLab/Qwen3.8-Flash-Next-GSQ-RCO-GGUF
framework: strata
binary: strata
model: IQ2_XS/Qwen3.8-Flash-Next-GSQ-RCO-IQ2_XS-00001-of-00002.gguf"#;
        let spec = resolve("qwen3.8-flash-next-125b", STRATA_TEMPLATE).unwrap();
        assert_eq!(
            spec.extra_args.len(),
            0,
            "无额外参数时应为空：{:?}",
            spec.extra_args
        );
        assert_eq!(spec.engine.as_deref(), Some("strata"));
    }

    /* ---- 任务 9：模板可被 resolve 识别（Strata 引擎注册）---- */

    /// QwenFlashNextSchema 必须在 schema 注册表里，否则 resolve 会报「暂不支持」。
    #[test]
    fn strata_model_is_registered() {
        let names = supported_models();
        assert!(
            names.iter().any(|n| n == &"qwen3.8-flash-next-125b"),
            "qwen3.8-flash-next-125b 必须在支持模型列表里：{names:?}"
        );
    }

    /* ---- GPU 自适应档位（gpu_profiles）---- */

    /// 专供 gpu_profiles 语法测试的合成正文（带缩进注释）。
    const SYNTHETIC_PROFILES: &str = r#"template: Synthetic
model_id: qwen3.6-35b-a3b
engine: strata
source: https://hf-mirror.com/example/Qwen3.6-35B-A3B-GGUF
model: Qwen3.6-35B-A3B-UD-Q4_K_XL.gguf
family: qwen36
model_quant: ud-q4_k_xl
context: 65536
kv: int8
mtp: on
vision: on
parallel: 1
gpu_profiles:
  # 缩进注释：档位推导依据
  default: context=65536 parallel=1 kv=int8 mtp=on vision=on
  12g: context=45056 parallel=1 kv=int8 mtp=off vision=off
  P40: context=106496 parallel=1 kv=int8 mtp=off vision=off"#;

    #[test]
    fn parses_gpu_profiles_block() {
        let spec = resolve("qwen3.6-35b-a3b", SYNTHETIC_PROFILES).unwrap();
        assert_eq!(spec.gpu_profiles.len(), 3);
        let d = &spec.gpu_profiles["default"];
        assert_eq!(d.context, Some(65536));
        assert_eq!(d.parallel, Some(1));
        assert_eq!(d.kv.as_deref(), Some("int8"));
        assert_eq!(d.mtp, Some(true));
        assert_eq!(d.vision, Some(true));
        let p40 = &spec.gpu_profiles["P40"];
        assert_eq!(p40.context, Some(106496));
        assert_eq!(p40.mtp, Some(false));
    }

    #[test]
    fn gpu_profiles_unknown_field_is_rejected() {
        const T: &str = "template: X\nmodel_id: qwen3.6-35b-a3b\nengine: strata\n\
                         source: https://h/\nmodel: a.gguf\ngpu_profiles:\n  12g: foo=1\n";
        let e = resolve("qwen3.6-35b-a3b", T).unwrap_err();
        let msg = e.to_string();
        assert!(msg.contains("未知字段") && msg.contains("12g"), "{msg}");
    }

    #[test]
    fn gpu_profiles_bad_int_is_rejected() {
        const T: &str = "template: X\nmodel_id: qwen3.6-35b-a3b\nengine: strata\n\
                         source: https://h/\nmodel: a.gguf\ngpu_profiles:\n  12g: context=abc\n";
        let e = resolve("qwen3.6-35b-a3b", T).unwrap_err();
        assert!(e.to_string().contains("不是合法正整数"), "{e}");
    }

    #[test]
    fn select_exact_name_wins() {
        let spec = resolve("qwen3.6-35b-a3b", SYNTHETIC_PROFILES).unwrap();
        // P40 精确档优先于 24g 档（P40 24 GiB）
        let p = select_gpu_profile("P40", Some(24 * 1024 * 1024 * 1024), &spec.gpu_profiles);
        assert_eq!(p.context, Some(106496));
        assert_eq!(p.mtp, Some(false));
    }

    #[test]
    fn select_tier_round_up() {
        let spec = resolve("qwen3.6-35b-a3b", SYNTHETIC_PROFILES).unwrap();
        let gib = 1024 * 1024 * 1024;
        // 2080 11 GiB → 12g；3080Ti 12 GiB → 12g
        assert_eq!(
            select_gpu_profile("RTX 2080", Some(11 * gib), &spec.gpu_profiles).context,
            Some(45056)
        );
        assert_eq!(
            select_gpu_profile("RTX 3080TI", Some(12 * gib), &spec.gpu_profiles).context,
            Some(45056)
        );
        // 无精确档的型号走档位：4090 24 GiB → 24g（合成表无 24g → default）
        assert_eq!(
            select_gpu_profile("RTX 4090", Some(24 * gib), &spec.gpu_profiles).context,
            Some(65536)
        );
        // V100S 精确档存在 → 精确命中
        assert_eq!(
            select_gpu_profile("V100S", Some(32 * gib), &spec.gpu_profiles).context,
            Some(65536)
        );
    }

    #[test]
    fn select_default_fallback() {
        let spec = resolve("qwen3.6-35b-a3b", SYNTHETIC_PROFILES).unwrap();
        // 未知型号 + None vram → default
        let p = select_gpu_profile("UNKNOWN-CARD", None, &spec.gpu_profiles);
        assert_eq!(p.context, Some(65536));
        // 无 default 的表 → 全 None 空覆盖
        let empty = GpuProfiles::new();
        let p2 = select_gpu_profile("P40", Some(24 * 1024 * 1024 * 1024), &empty);
        assert_eq!(p2, GpuProfileParams::default());
    }

    #[test]
    fn apply_overrides_fields_and_flags() {
        let spec = resolve("qwen3.6-35b-a3b", SYNTHETIC_PROFILES).unwrap();
        let p = select_gpu_profile(
            "RTX 3080TI",
            Some(12 * 1024 * 1024 * 1024),
            &spec.gpu_profiles,
        );
        let out = apply_gpu_profile(&spec, &p);
        // 字段层
        assert_eq!(out.context, 45056);
        // extra_args 层：--context 45056 恰一次、无 65536
        let ctx_count = out.extra_args.iter().filter(|a| *a == "--context").count();
        assert_eq!(ctx_count, 1, "extra_args={:?}", out.extra_args);
        let idx = out
            .extra_args
            .iter()
            .position(|a| a == "--context")
            .unwrap();
        assert_eq!(out.extra_args[idx + 1], "45056");
        assert!(!out.extra_args.iter().any(|a| a == "65536"));
        // --mtp 删除（12g 档 mtp=off）
        assert!(!out.extra_args.iter().any(|a| a == "--mtp"));
        // --vision off 存在
        let v_idx = out.extra_args.iter().position(|a| a == "--vision").unwrap();
        assert_eq!(out.extra_args[v_idx + 1], "off");
        // 未提 flag 原样保留
        assert!(out.extra_args.contains(&"--family".to_string()));
        assert!(out.extra_args.contains(&"--model".to_string()));
        assert!(out.extra_args.contains(&"--kv".to_string()));
    }

    #[test]
    fn apply_keeps_unmentioned_flags() {
        let spec = resolve("qwen3.6-35b-a3b", SYNTHETIC_PROFILES).unwrap();
        // default 档只改 context/parallel/kv/mtp/vision —— 构造只含 context 的 profile
        let p = GpuProfileParams {
            context: Some(32768),
            ..Default::default()
        };
        let out = apply_gpu_profile(&spec, &p);
        assert_eq!(out.context, 32768);
        // --parallel / --kv / --mtp / --vision / --family / --model 均不受影响
        assert!(out.extra_args.contains(&"--parallel".to_string()));
        assert!(out.extra_args.contains(&"--kv".to_string()));
        assert!(out.extra_args.contains(&"--mtp".to_string()));
        assert!(out.extra_args.contains(&"--vision".to_string()));
        assert!(out.extra_args.contains(&"--family".to_string()));
        assert!(out.extra_args.contains(&"--model".to_string()));
    }

    #[test]
    fn apply_llama_profile() {
        const T: &str = r#"template: default
model_id: qwen3.8-27b
source: https://hf-mirror.com/
repository: unsloth/Qwen3.8-27B-GGUF
model: Qwen3.8-27B-UD-Q4_K_M.gguf
context: 65536
gpu_layers: 99
parallel: 1
batch: 2048
ubatch: 512
cache_k: q8_0
cache_v: q8_0
flash_attn: on
gpu_profiles:
  P40: context=73728 parallel=1 batch=512 ubatch=128 cache_k=q4_0 cache_v=q4_0 flash_attn=off gpu_layers=99"#;
        let spec = resolve("qwen3.8-27b", T).unwrap();
        let p = select_gpu_profile("P40", Some(24 * 1024 * 1024 * 1024), &spec.gpu_profiles);
        let out = apply_gpu_profile(&spec, &p);
        assert_eq!(out.context, 73728);
        assert_eq!(out.cache_k, "q4_0");
        assert_eq!(out.cache_v, "q4_0");
        assert!(!out.flash_attn);
        // extra_args：--parallel 1 替换、--ubatch-size 128 替换
        let par_idx = out
            .extra_args
            .iter()
            .position(|a| a == "--parallel")
            .unwrap();
        assert_eq!(out.extra_args[par_idx + 1], "1");
        let ub_idx = out
            .extra_args
            .iter()
            .position(|a| a == "--ubatch-size")
            .unwrap();
        assert_eq!(out.extra_args[ub_idx + 1], "128");
        assert!(!out.extra_args.iter().any(|a| a == "512"));
    }

    #[test]
    fn builtin_qwen36_profiles_end_to_end() {
        let text = builtin_default_template("qwen3.6-35b-a3b").expect("内置模板必须存在");
        let gib = 1024 * 1024 * 1024;
        // 逐卡 select+apply，断言 §2.1 档位表数值
        let cases: &[(&str, u64, u32, u32, bool, bool)] = &[
            ("RTX 3080TI", 12 * gib, 45056, 1, false, false),
            ("RTX 2080", 11 * gib, 45056, 1, false, false),
            ("RTX 4090", 24 * gib, 106496, 1, true, true),
            ("RTX 3090", 24 * gib, 106496, 1, true, true),
            ("P40", 24 * gib, 106496, 1, false, false),
            ("V100S", 32 * gib, 131072, 1, true, true),
            ("RTX 5090", 32 * gib, 131072, 1, true, true),
            ("RTX 4090-48G", 48 * gib, 131072, 1, true, true),
            ("A800", 80 * gib, 131072, 2, true, true),
        ];
        for &(gpu, vram, ctx, par, mtp, vision) in cases {
            let spec = resolve_for_gpu("qwen3.6-35b-a3b", text, gpu, Some(vram)).unwrap();
            assert_eq!(spec.context, ctx, "gpu={gpu}");
            let par_idx = spec
                .extra_args
                .iter()
                .position(|a| a == "--parallel")
                .unwrap();
            assert_eq!(
                spec.extra_args[par_idx + 1].parse::<u32>().unwrap(),
                par,
                "gpu={gpu}"
            );
            assert_eq!(
                spec.extra_args.iter().any(|a| a == "--mtp"),
                mtp,
                "gpu={gpu}"
            );
            let v_idx = spec
                .extra_args
                .iter()
                .position(|a| a == "--vision")
                .unwrap();
            assert_eq!(
                spec.extra_args[v_idx + 1],
                if vision { "on" } else { "off" },
                "gpu={gpu}"
            );
        }
    }

    #[test]
    fn resolve_for_gpu_matches_manual() {
        let text = builtin_default_template("qwen3.6-35b-a3b").unwrap();
        let gib = 1024 * 1024 * 1024;
        let a = resolve_for_gpu("qwen3.6-35b-a3b", text, "P40", Some(24 * gib)).unwrap();
        let spec = resolve("qwen3.6-35b-a3b", text).unwrap();
        let p = select_gpu_profile("P40", Some(24 * gib), &spec.gpu_profiles);
        let b = apply_gpu_profile(&spec, &p);
        assert_eq!(a, b);
    }

    #[test]
    fn user_template_without_profiles_is_noop() {
        const T: &str = r#"template: default
model_id: qwen3.8-27b
source: https://hf-mirror.com/
repository: unsloth/Qwen3.8-27B-GGUF
model: Qwen3.8-27B-UD-Q4_K_M.gguf
context: 32768
gpu_layers: 99"#;
        let spec = resolve("qwen3.8-27b", T).unwrap();
        assert!(spec.gpu_profiles.is_empty());
        let p = select_gpu_profile("P40", Some(24 * 1024 * 1024 * 1024), &spec.gpu_profiles);
        let out = apply_gpu_profile(&spec, &p);
        assert_eq!(out, spec, "无档位表的模板 apply 后必须逐字段相等");
    }

    #[test]
    fn strata_profiles_only_use_strata_keys() {
        // 内置 Strata 模板的 profile 键集 ⊆ Strata 允许集
        for model in ["qwen3.6-35b-a3b", "qwen3.8-flash-next-125b"] {
            let text = builtin_default_template(model).unwrap();
            let spec = resolve(model, text).unwrap();
            for (profile, params) in &spec.gpu_profiles {
                // Strata profile 不得设置 llama.cpp 专属字段
                assert!(
                    params.cache_k.is_none()
                        && params.cache_v.is_none()
                        && params.flash_attn.is_none()
                        && params.gpu_layers.is_none()
                        && params.batch.is_none()
                        && params.ubatch.is_none()
                        && params.image_max_tokens.is_none()
                        && params.mtmd_batch_max_tokens.is_none()
                        && params.cache_reuse.is_none(),
                    "Strata profile `{profile}` 不得包含 llama.cpp 专属字段：{params:?}"
                );
            }
        }
    }

    #[test]
    fn llama_profiles_only_use_llama_keys() {
        // 内置 llama.cpp 模板的 profile 键集 ⊆ llama.cpp 允许集
        for model in ["qwen3.8-27b", "qwen3.8-27b-uncensored", "qwen2.5-0.5b"] {
            let text = builtin_default_template(model).unwrap();
            let spec = resolve(model, text).unwrap();
            for (profile, params) in &spec.gpu_profiles {
                assert!(
                    params.kv.is_none() && params.mtp.is_none() && params.vision.is_none(),
                    "llama.cpp profile `{profile}` 不得包含 Strata 专属字段：{params:?}"
                );
            }
        }
    }

    #[test]
    fn normalize_gpu_name_matches_provider_rules() {
        assert_eq!(normalize_gpu_name("4090"), "RTX 4090");
        assert_eq!(normalize_gpu_name("4090_48G"), "RTX 4090-48G");
        assert_eq!(normalize_gpu_name("3080Ti"), "RTX 3080TI");
        assert_eq!(normalize_gpu_name("RTX 3080TI"), "RTX 3080TI");
        assert_eq!(normalize_gpu_name("p40"), "P40");
        assert_eq!(normalize_gpu_name("V100S"), "V100S");
        assert_eq!(normalize_gpu_name(""), "unknown");
    }

    #[test]
    fn vram_tier_boundaries() {
        let gib = 1024 * 1024 * 1024;
        assert_eq!(vram_tier(12 * gib), "12g");
        assert_eq!(vram_tier(11 * gib), "12g");
        assert_eq!(vram_tier(13 * gib), "24g");
        assert_eq!(vram_tier(24 * gib), "24g");
        assert_eq!(vram_tier(25 * gib), "32g");
        assert_eq!(vram_tier(32 * gib), "32g");
        assert_eq!(vram_tier(33 * gib), "48g");
        assert_eq!(vram_tier(48 * gib), "48g");
        assert_eq!(vram_tier(49 * gib), "80g");
        assert_eq!(vram_tier(80 * gib), "80g");
        assert_eq!(vram_tier(96 * gib), "80g");
    }

    /// qwen3.8-27b / -uncensored（llama.cpp）逐卡端到端档位断言。
    #[test]
    fn builtin_qwen38_27b_profiles_end_to_end() {
        /// (gpu, vram, context, gpu_layers, batch, ubatch, cache_k, flash_attn, parallel)
        type Case = (
            &'static str,
            u64,
            u32,
            u32,
            u32,
            u32,
            &'static str,
            bool,
            u32,
        );
        let gib = 1024 * 1024 * 1024;
        for model in ["qwen3.8-27b", "qwen3.8-27b-uncensored"] {
            let text = builtin_default_template(model).unwrap();
            let cases: &[Case] = &[
                ("RTX 3080TI", 12 * gib, 8192, 28, 512, 128, "q8_0", true, 1),
                ("RTX 4090", 24 * gib, 32768, 99, 1024, 256, "q8_0", true, 1),
                ("P40", 24 * gib, 73728, 99, 512, 128, "q4_0", false, 1),
                (
                    "RTX 4090-48G",
                    48 * gib,
                    131072,
                    99,
                    2048,
                    512,
                    "q8_0",
                    true,
                    1,
                ),
                ("A800", 80 * gib, 131072, 99, 4096, 1024, "q8_0", true, 2),
            ];
            for &(gpu, vram, ctx, layers, batch, ubatch, ck, fa, par) in cases {
                let spec = resolve_for_gpu(model, text, gpu, Some(vram)).unwrap();
                assert_eq!(spec.context, ctx, "model={model} gpu={gpu}");
                assert_eq!(spec.gpu_layers, layers, "model={model} gpu={gpu}");
                assert_eq!(spec.batch, batch, "model={model} gpu={gpu}");
                assert_eq!(spec.ubatch, ubatch, "model={model} gpu={gpu}");
                assert_eq!(spec.cache_k, ck, "model={model} gpu={gpu}");
                assert_eq!(spec.flash_attn, fa, "model={model} gpu={gpu}");
                let par_idx = spec
                    .extra_args
                    .iter()
                    .position(|a| a == "--parallel")
                    .unwrap();
                assert_eq!(
                    spec.extra_args[par_idx + 1].parse::<u32>().unwrap(),
                    par,
                    "model={model} gpu={gpu}"
                );
                let ub_idx = spec
                    .extra_args
                    .iter()
                    .position(|a| a == "--ubatch-size")
                    .unwrap();
                assert_eq!(
                    spec.extra_args[ub_idx + 1].parse::<u32>().unwrap(),
                    ubatch,
                    "model={model} gpu={gpu}"
                );
            }
        }
    }

    /// qwen3.8-flash-next-125b（Strata）逐卡端到端档位断言。
    #[test]
    fn builtin_flash_next_125b_profiles_end_to_end() {
        let text = builtin_default_template("qwen3.8-flash-next-125b").unwrap();
        let gib = 1024 * 1024 * 1024;
        // (gpu, vram, context, parallel, mtp, vision)
        let cases: &[(&str, u64, u32, u32, bool, bool)] = &[
            ("RTX 3080TI", 12 * gib, 40960, 1, false, false),
            ("RTX 4090", 24 * gib, 98304, 1, false, false),
            ("P40", 24 * gib, 81920, 1, false, false),
            ("V100S", 32 * gib, 131072, 1, true, true),
            ("RTX 4090-48G", 48 * gib, 131072, 1, true, true),
            ("A800", 80 * gib, 131072, 2, true, true),
        ];
        for &(gpu, vram, ctx, par, mtp, vision) in cases {
            let spec = resolve_for_gpu("qwen3.8-flash-next-125b", text, gpu, Some(vram)).unwrap();
            assert_eq!(spec.context, ctx, "gpu={gpu}");
            assert_eq!(
                spec.extra_args.iter().any(|a| a == "--mtp"),
                mtp,
                "gpu={gpu}"
            );
            let v_idx = spec
                .extra_args
                .iter()
                .position(|a| a == "--vision")
                .unwrap();
            assert_eq!(
                spec.extra_args[v_idx + 1],
                if vision { "on" } else { "off" },
                "gpu={gpu}"
            );
            let par_idx = spec
                .extra_args
                .iter()
                .position(|a| a == "--parallel")
                .unwrap();
            assert_eq!(
                spec.extra_args[par_idx + 1].parse::<u32>().unwrap(),
                par,
                "gpu={gpu}"
            );
        }
    }

    /// qwen2.5-0.5b（llama.cpp）逐卡端到端档位断言（default 兜底 + P40 关 FA）。
    #[test]
    fn builtin_qwen25_05b_profiles_end_to_end() {
        let text = builtin_default_template("qwen2.5-0.5b").unwrap();
        let gib = 1024 * 1024 * 1024;
        // 4090 24 GiB：无 24g 档 → default（FA on）
        let spec = resolve_for_gpu("qwen2.5-0.5b", text, "RTX 4090", Some(24 * gib)).unwrap();
        assert_eq!(spec.context, 262144);
        assert!(spec.flash_attn);
        // RoPE 外推参数（YaRN 8x）必须透传
        assert!(spec.extra_args.iter().any(|a| a == "--rope-scaling"));
        assert!(spec.extra_args.iter().any(|a| a == "--rope-scale"));
        assert!(spec.extra_args.iter().any(|a| a == "--yarn-orig-ctx"));
        // P40 精确档：关 FA
        let spec = resolve_for_gpu("qwen2.5-0.5b", text, "P40", Some(24 * gib)).unwrap();
        assert_eq!(spec.context, 262144);
        assert!(!spec.flash_attn);
    }

    /// default_config_fits_vram 边界：相等 → true；差 1 字节 → false；0 显存 → false。
    #[test]
    fn default_config_fits_vram_boundaries() {
        assert!(default_config_fits_vram(100, 100), "相等应支撑");
        assert!(!default_config_fits_vram(101, 100), "差 1 字节不支撑");
        assert!(!default_config_fits_vram(1, 0), "0 显存不支撑");
        assert!(default_config_fits_vram(0, 0), "0 需求 0 显存支撑");
    }

    /// apply_gpu_profile 读 threads：档位给了 → spec.threads 覆盖；未给 → None。
    #[test]
    fn apply_gpu_profile_threads() {
        let base = ModelDeploySpec {
            template_name: "t".into(),
            engine: None,
            sha256: None,
            alias: None,
            image_id: None,
            model_file: "m.gguf".into(),
            download_url: "https://x/m.gguf".into(),
            aux_files: Vec::new(),
            context: 8192,
            gpu_layers: 99,
            batch: 512,
            ubatch: 128,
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
            extra_args: Vec::new(),
            resource_vram_bytes: None,
            resource_memory_bytes: None,
            resource_disk_bytes: None,
            model_params: ModelSpecParams::default(),
            gpu_profiles: Default::default(),
        };
        // 档位给 threads=4 → 覆盖
        let p = GpuProfileParams {
            threads: Some(4),
            ..Default::default()
        };
        let out = apply_gpu_profile(&base, &p);
        assert_eq!(out.threads, Some(4));
        // 档位未给 threads → 保持 None
        let p2 = GpuProfileParams::default();
        let out2 = apply_gpu_profile(&base, &p2);
        assert_eq!(out2.threads, None);
    }

    /// 新增模板文件的契约守护：每个内置模板都必须能被 `resolve` 解析，
    /// 且 `(MODEL_ID, SLOT, DISPLAY)` 三元组完整。
    ///
    /// 这条测试是「按规则加文件即可扩展」的回归门禁——文件加进来但常量
    /// 拼错/模板正文语法错误时，编译能过但 `mangosteen deploy` 会失败。
    #[test]
    fn every_builtin_template_satisfies_extension_contract() {
        assert!(!BUILTIN_TEMPLATES.is_empty(), "至少要有一个内置模板");
        for (model, slot, display, text) in BUILTIN_TEMPLATES {
            assert!(!model.trim().is_empty(), "MODEL_ID 不能为空");
            assert!(!slot.trim().is_empty(), "{model} 的 SLOT 不能为空");
            assert!(
                !display.trim().is_empty(),
                "{model}/{slot} 的 DISPLAY 不能为空"
            );
            let spec = resolve(model, text)
                .unwrap_or_else(|e| panic!("内置模板 {model}/{slot} 无法解析：{e}"));
            assert!(
                !spec.download_url.is_empty(),
                "{model}/{slot} 缺少可下载地址"
            );
        }
    }
}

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
