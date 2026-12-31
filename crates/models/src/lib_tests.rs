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

#[test]
fn kv_cache_factor_uses_template_calibration() {
    assert!((kv_cache_factor(uncensored()) - 0.28).abs() < 1e-9);
    assert!((kv_cache_factor_for_model("qwen3.8-27b-uncensored") - 0.28).abs() < 1e-9);
    assert!((kv_cache_factor("template: plain\ncontext: 8192") - 1.0).abs() < 1e-9);
    // 越界系数不生效
    assert!((kv_cache_factor("kv_cache_factor: 2.0") - 1.0).abs() < 1e-9);
    assert!((kv_cache_factor("kv_cache_factor: -0.1") - 1.0).abs() < 1e-9);
}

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
    // 字段层：context 以模板为唯一真相源，档位不覆盖
    assert_eq!(out.context, 65536);
    // extra_args 层：--context 保持模板值 65536 恰一次
    let ctx_count = out.extra_args.iter().filter(|a| *a == "--context").count();
    assert_eq!(ctx_count, 1, "extra_args={:?}", out.extra_args);
    let idx = out
        .extra_args
        .iter()
        .position(|a| a == "--context")
        .unwrap();
    assert_eq!(out.extra_args[idx + 1], "65536");
    assert!(!out.extra_args.iter().any(|a| a == "45056"));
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
    // 构造只含 context 的 profile，验证 context 不被覆盖、其余 flag 原样保留
    let p = GpuProfileParams {
        context: Some(32768),
        ..Default::default()
    };
    let out = apply_gpu_profile(&spec, &p);
    assert_eq!(out.context, 65536);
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
    assert_eq!(out.context, 65536);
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
    // 逐卡 select+apply：context 统一以模板声明为准（65536），档位只调其余参数。
    // 64K 红线下 12g/11g 卡由 resource_vram_bytes 在选卡阶段排除，不再纳入档位表。
    let cases: &[(&str, u64, u32, u32, bool, bool)] = &[
        ("RTX 4090", 24 * gib, 65536, 1, true, true),
        ("RTX 3090", 24 * gib, 65536, 1, true, true),
        ("P40", 24 * gib, 65536, 1, false, false),
        ("V100S", 32 * gib, 65536, 1, true, true),
        ("RTX 5090", 32 * gib, 65536, 1, true, true),
        ("RTX 4090-48G", 48 * gib, 65536, 1, true, true),
        ("A800", 80 * gib, 65536, 2, true, true),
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
        // 真机实测 64K + q8_0 KV 仅占 18.7 GiB，24g 档恢复（batch 1024 留余量），
        // 12G 卡由 resource_vram_bytes（20/21 GiB）排除；P40 仍用 q4_0 + 关 FA。
        let vram_req = resolve(model, text).unwrap().resource_vram_bytes.unwrap();
        assert!(vram_req > 12 * gib && vram_req < 24 * gib, "model={model}");
        let cases: &[Case] = &[
            ("RTX 4090", 24 * gib, 65536, 99, 1024, 512, "q8_0", true, 1),
            ("P40", 24 * gib, 65536, 99, 512, 128, "q4_0", false, 1),
            (
                "RTX 4090-48G",
                48 * gib,
                65536,
                99,
                2048,
                512,
                "q8_0",
                true,
                1,
            ),
            ("A800", 80 * gib, 65536, 99, 4096, 1024, "q8_0", true, 2),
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
    // 64K 红线下 12g 卡由 resource_vram_bytes 排除，档位表从 24g 起。
    let cases: &[(&str, u64, u32, u32, bool, bool)] = &[
        ("RTX 4090", 24 * gib, 65536, 1, false, false),
        ("P40", 24 * gib, 65536, 1, false, false),
        ("V100S", 32 * gib, 65536, 1, true, true),
        ("RTX 4090-48G", 48 * gib, 65536, 1, true, true),
        ("A800", 80 * gib, 65536, 2, true, true),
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
        engine_install_requirement: None,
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
/// `minimax-h3` 模板由内嵌 bundle 自管权重：不声明 model/repository，
/// engine 分发到 ComfyUI，验收参数进入 extra_args。
#[test]
fn minimax_h3_template_is_engine_managed() {
    let text = BUILTIN_TEMPLATES
        .iter()
        .find(|(m, s, _, _)| *m == "minimax-h3" && *s == "default")
        .map(|(_, _, _, t)| *t)
        .expect("内置模板必须包含 minimax-h3/default");
    assert!(text.contains("model_provisioning: engine_managed"));
    let spec = resolve("minimax-h3", text).unwrap();
    assert_eq!(spec.engine.as_deref(), Some("comfyui"));
    assert_eq!(
        spec.parsed_engine(),
        Some(mangosteen_core::config::InferenceEngine::ComfyUI)
    );
    assert_eq!(spec.download_url, "");
    assert!(spec.aux_files.is_empty());
    assert_eq!(spec.resource_vram_bytes, Some(25769803776));
    // 必须使用优云智算预装 CUDA 13.2 + PyTorch 2.13 的专属镜像，
    // 不能用缺 torch 的平台默认镜像 compshareImage-1t4xyz67cfmh。
    assert_eq!(
        spec.image_id.as_deref(),
        Some("compshareImage-1t1vuerl80np")
    );
    assert!(spec
        .extra_args
        .windows(2)
        .any(|w| w == ["--h3-duration", "5"]));
    assert!(spec
        .extra_args
        .windows(2)
        .any(|w| w == ["--comfyui-port", "8188"]));
    assert!(!spec.extra_args.iter().any(|a| a == "--h3-accept"));
}

/// CLI `--duration 15 --accept` 覆盖模板正文后，经 schema 透传为插件参数。
#[test]
fn minimax_h3_cli_overrides_flow_into_extra_args() {
    let text = BUILTIN_TEMPLATES
        .iter()
        .find(|(m, s, _, _)| *m == "minimax-h3" && *s == "default")
        .map(|(_, _, _, t)| *t)
        .expect("内置模板必须包含 minimax-h3/default")
        .replace("h3_duration: 5", "h3_duration: 15")
        .replace("h3_accept: false", "h3_accept: true");
    let spec = resolve("minimax-h3", &text).unwrap();
    assert!(spec
        .extra_args
        .windows(2)
        .any(|w| w == ["--h3-duration", "15"]));
    assert!(spec.extra_args.iter().any(|a| a == "--h3-accept"));
}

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
        if text.contains("model_provisioning: engine_managed") {
            // 引擎自管权重的模板（minimax-h3）由内嵌 bundle 供给，无 framework 下载地址
            assert_eq!(spec.engine.as_deref(), Some("comfyui"));
            assert!(spec.resource_vram_bytes.is_some());
        } else {
            assert!(
                !spec.download_url.is_empty(),
                "{model}/{slot} 缺少可下载地址"
            );
        }
    }
}

/// Qwen4-35B-A3B-FP8 的 20.5GB N-gram 表由 vLLM 自动放主机内存，GPU 常驻
/// 仅 39.7GB：48GB 单卡无需 cpu_offload_gb；需声明 nightly 版本要求与
/// FP8 KV/indexer 参数，且磁盘需求不超过平台 100GiB。
#[test]
fn qwen4_35b_a3b_fp8_declares_nightly_and_fp8_kv_without_cpu_offload() {
    let (_, _, _, text) = BUILTIN_TEMPLATES
        .iter()
        .find(|(m, _, _, _)| *m == "qwen4-35b-a3b-fp8")
        .expect("qwen4-35b-a3b-fp8 内置模板必须存在");
    let spec = resolve("qwen4-35b-a3b-fp8", text).expect("模板必须可解析");
    assert_eq!(
        spec.engine_install_requirement.as_deref(),
        Some("vllm>=0.36.0.dev0"),
        "Qwen4 MoE 需 vLLM nightly（0.35.0 尚无 qwen4_moe）"
    );
    assert!(
        !spec
            .extra_args
            .iter()
            .any(|a| a.starts_with("--cpu-offload-gb")),
        "48GB 单卡不应卸载主权重到 CPU"
    );
    assert!(spec
        .extra_args
        .windows(2)
        .any(|w| w == ["--kv-cache-dtype", "fp8"]));
    assert!(spec
        .extra_args
        .windows(2)
        .any(|w| w == ["--attention-config.indexer_kv_dtype", "fp8"]));
    assert!(spec
        .extra_args
        .iter()
        .any(|a| a == "--disable-flashinfer-autotune"));
    assert!(
        spec.extra_args
            .iter()
            .any(|a| a == "--enable-auto-tool-choice"),
        "0.36.0rc nightly 已注册 qwen4 原生解析器，需开启工具调用供 WorkBuddy Agent 使用"
    );
    assert!(spec
        .extra_args
        .windows(2)
        .any(|w| w == ["--tool-call-parser", "qwen4"]));
    assert!(spec
        .extra_args
        .windows(2)
        .any(|w| w == ["--reasoning-parser", "qwen4"]));
    // 权重复用系统模型库，无需本节点下载；仅需 vLLM 依赖与临时缓存 20 GiB
    assert_eq!(spec.resource_disk_bytes, Some(20 << 30));
    assert_eq!(
        spec.context, 131072,
        "4090-48G 实测 128K 可运行且 KV 利用率更高"
    );
}

#[test]
fn apply_gpu_profile_keeps_template_context_for_all_engines() {
    // 所有引擎（vLLM / Strata / llama.cpp）统一以模型模板 context 为唯一真相源
    let profile = GpuProfileParams {
        context: Some(65536),
        ..Default::default()
    };
    let (_, _, _, vllm_text) = BUILTIN_TEMPLATES
        .iter()
        .find(|(m, _, _, _)| *m == "qwen4-35b-a3b-fp8")
        .expect("内置 FP8 模板必须存在");
    let vllm = apply_gpu_profile(&resolve("qwen4-35b-a3b-fp8", vllm_text).unwrap(), &profile);
    assert_eq!(vllm.context, 131072, "vLLM 模板 context 不可被档位覆盖");

    let strata = apply_gpu_profile(
        &resolve("qwen3.8-27b-uncensored", uncensored()).unwrap(),
        &profile,
    );
    assert_eq!(strata.context, 65536, "Strata 模板 context 不可被档位覆盖");
    assert!(
        !strata
            .extra_args
            .windows(2)
            .any(|w| w == ["--context", "32768"]),
        "Strata --context 不应被档位值替换"
    );
}

#[test]
fn all_builtin_llm_templates_meet_64k_context_floor() {
    // 64K 上下文窗口红线：仅约束对话 LLM 模板；非对话引擎（扩散图像/音频服务）
    // 的 context 字段只是占位值，不参与 KV 缓存预算，按引擎声明通用排除。
    for (model_id, _, _, text) in BUILTIN_TEMPLATES {
        let spec =
            resolve(model_id, text).unwrap_or_else(|e| panic!("内置模板 {model_id} 解析失败：{e}"));
        if matches!(spec.engine.as_deref(), Some("comfyui" | "audio-service")) {
            continue;
        }
        assert!(
            spec.context >= 65536,
            "{model_id} 上下文 {} < 65536",
            spec.context
        );
        for (profile, params) in &spec.gpu_profiles {
            if let Some(ctx) = params.context {
                assert!(
                    ctx >= 65536,
                    "{model_id} 档位 {profile} 上下文 {ctx} < 65536"
                );
            }
        }
    }
}

/// qwen3-0.6b-vllm-smoke 的 YaRN 外推必须走 vLLM 0.31.0 支持的
/// `--hf-overrides`（而非已废弃的 `--rope-scaling` 等 CLI 参数），
/// 且同步声明 max_position_embeddings=65536 以通过 derived_max_model_len 校验。
#[test]
fn builtin_vllm_smoke_uses_hf_overrides_for_yarn() {
    let text = builtin_default_template("qwen3-0.6b-vllm-smoke").unwrap();
    let spec = resolve("qwen3-0.6b-vllm-smoke", text).unwrap();
    assert_eq!(spec.context, 65536);
    let pos = spec
        .extra_args
        .iter()
        .position(|a| a == "--hf-overrides")
        .expect("缺少 --hf-overrides");
    let json = &spec.extra_args[pos + 1];
    assert!(json.contains("\"rope_type\": \"yarn\""), "JSON={json}");
    assert!(json.contains("\"factor\": 2"), "JSON={json}");
    assert!(
        json.contains("\"original_max_position_embeddings\": 32768"),
        "JSON={json}"
    );
    assert!(
        json.contains("\"max_position_embeddings\": 65536"),
        "JSON={json}"
    );
    for removed in ["--rope-scaling", "--rope-scale", "--yarn-orig-ctx"] {
        assert!(!spec.extra_args.iter().any(|a| a == removed));
    }
}

#[test]
fn auto_context_tier_scales_64k_to_128k_and_256k_by_vram() {
    let gib = 1024_u64 * 1024 * 1024;
    // 基线：64K 需 20 GiB（其中权重 ~2 GiB、KV ~18 GiB），native 131072
    let (base_ctx, base_vram, weight, native) = (65_536, 20 * gib, 2 * gib, Some(131_072));
    assert_eq!(
        auto_context_tier(base_ctx, base_vram, weight, native, 20 * gib),
        65_536,
        "仅够 64K 时保持 64K"
    );
    assert_eq!(
        auto_context_tier(base_ctx, base_vram, weight, native, 40 * gib),
        131_072,
        "显存足够时自动扩到 128K"
    );
    assert_eq!(
        auto_context_tier(base_ctx, base_vram, weight, native, 80 * gib),
        262_144,
        "native 131072 允许 YaRN 2× 到 256K，80 GiB 足够（需 56 GiB）"
    );
    // native 65536 → YaRN 2× 上限 128K，显存再大也不越界
    assert_eq!(
        auto_context_tier(base_ctx, base_vram, weight, Some(65_536), 200 * gib),
        131_072,
        "native 64K 最多 2× 外推到 128K"
    );
    // native 32768（Qwen3-0.6B）最多 YaRN 2× → 64K
    assert_eq!(
        auto_context_tier(base_ctx, base_vram, weight, Some(32_768), 200 * gib),
        65_536,
        "native 32K 最多 2× 外推到 64K，不强推 128K/256K"
    );
}

#[test]
fn qwen3_0_6b_smoke_enforce_eager_skips_cuda_graph_capture() {
    use crate::qwen3_0_6b_vllm_smoke;
    let spec = resolve(
        qwen3_0_6b_vllm_smoke::MODEL_ID,
        qwen3_0_6b_vllm_smoke::TEMPLATE,
    )
    .expect("内置 0.6B 模板解析");
    assert!(
        spec.extra_args.iter().any(|a| a == "--enforce-eager"),
        "0.6B 冒烟模板应跳过 CUDA graph capture 以压缩冷启动耗时：{:?}",
        spec.extra_args
    );
}

/// 第 1、2 批 6 个媒体模型注册门禁：模型清单、schema 分派、
/// 独占端口与共享卷镜像声明必须全部齐备且互不冲突。
#[test]
fn batch_one_and_two_media_templates_are_registered_and_isolated() {
    let cases: &[(&str, &str, &str, &str)] = &[
        ("sdxl-base", "comfyui", "--comfyui-port", "8189"),
        ("z-image-turbo", "comfyui", "--comfyui-port", "8190"),
        ("qwen-image-edit-2511", "comfyui", "--comfyui-port", "8191"),
        ("kokoro-82m", "audio-service", "--audio-port", "8001"),
        (
            "whisper-large-v3-turbo",
            "audio-service",
            "--audio-port",
            "8002",
        ),
        ("cosyvoice3-0.5b", "audio-service", "--audio-port", "8003"),
    ];
    let names = supported_models();
    let mut ports = std::collections::HashSet::new();
    for (model, engine, port_flag, port) in cases {
        assert!(names.contains(model), "{model} 未出现在内置模型清单");
        if *engine == "comfyui" {
            assert!(ComfyUISchema.model_names().contains(model));
        } else {
            assert!(AudioServiceSchema.model_names().contains(model));
        }
        let text = builtin_default_template(model).expect("内置默认模板存在");
        let spec = resolve(model, text).unwrap_or_else(|e| panic!("{model} 解析失败：{e}"));
        assert_eq!(
            spec.engine.as_deref(),
            Some(*engine),
            "{model} 引擎分派错误"
        );
        assert!(
            spec.extra_args
                .windows(2)
                .any(|w| w[0] == *port_flag && w[1] == *port),
            "{model} 未透传独占端口 {port}：{:?}",
            spec.extra_args
        );
        assert!(ports.insert(*port), "媒体模型远端端口冲突：{port}");
        assert!(
            text.contains("image_id: compshareImage-1t1vuerl80np"),
            "{model} 未绑定共享卷零下载镜像"
        );
    }
}
