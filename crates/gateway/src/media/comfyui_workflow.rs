//! MiniMax-H3 7 作者工作流内嵌与 UI→API 转换（与已验证 Python 验收器等价）。
//!
//! 归属：**第二层 · API 网关 / 媒体 provider 内部实现**。
//!
//! ## 单一真相源
//!
//! 7 个作者工作流 JSON 与 `deploy-bundle.tar.gz/assets/workflows/` 同源，
//! 编译期 `include_str!` 内嵌；磁盘 JSON 零改动，所有转换仅在内存副本进行。
//! 与 `acceptance/run_all_workflows.py` 算法严格等价：
//!
//! - 按 `/object_info.input_order` 映射控件与连线；
//! - `mode=4` bypass 按输出名精确透传；
//! - `COMFY_AUTOGROW_V3` 扁平键 `values.a` / `values.b`；
//! - 输出节点反向可达剪枝；
//! - 中文 COMBO 显示文案还原为内部枚举；
//! - 5/10/15s 时长归一化：`PrimitiveFloat` / `seconds` / `duration` =
//!   `duration_sec`，`length` = `max(5, round(a*24)) + (5 - (n%17))%17`
//!   → 124 / 243 / 362 帧 @24fps。

use std::collections::{HashMap, HashSet};

use mangosteen_core::{MnError, MnResult};
use serde_json::{Map, Value};

use crate::comfyui_proxy;
use crate::media::model::GenerationRequest;

/* ------------------------------------------------------------------ 7 作者工作流 */

const H3_T2V: &str = include_str!("assets/workflows/h3_t2v.json");
const H3_I2V: &str = include_str!("assets/workflows/h3_i2v.json");
const H3_REF2VA: &str = include_str!("assets/workflows/h3_ref2va.json");
const H3_EASY: &str = include_str!("assets/workflows/h3_easy.json");
const H3_CINEMATIC: &str = include_str!("assets/workflows/h3_cinematic.json");
const H3_T8_8STEP: &str = include_str!("assets/workflows/h3_t8_8step.json");
const H3_T8_4STEP: &str = include_str!("assets/workflows/h3_t8_4step.json");

/// 7 条作者工作流清单：`(workflow_key, 别名, JSON正文)`。
pub static H3_WORKFLOWS: &[(&str, &[&str], &str)] = &[
    ("h3-t2v", &["h3-t2v", "t2v", "文生"], H3_T2V),
    ("h3-i2v", &["h3-i2v", "i2v", "图生"], H3_I2V),
    ("h3-ref2va", &["h3-ref2va", "ref2va", "多参"], H3_REF2VA),
    ("h3-easy", &["h3-easy", "easy", "一站式"], H3_EASY),
    (
        "h3-cinematic",
        &["h3-cinematic", "cinematic", "电影感"],
        H3_CINEMATIC,
    ),
    ("h3-t8-8step", &["h3-t8-8step", "t8-8step"], H3_T8_8STEP),
    ("h3-t8-4step", &["h3-t8-4step", "t8-4step"], H3_T8_4STEP),
];

/* ------------------------------------------------------------------ 通用工作流包 */

const SDXL_T2I: &str = include_str!("assets/workflows/sdxl_t2i.json");
const SDXL_I2I: &str = include_str!("assets/workflows/sdxl_i2i.json");
const ZIMAGE_T2I: &str = include_str!("assets/workflows/zimage_t2i.json");
const QWEN_EDIT: &str = include_str!("assets/workflows/qwen_edit.json");
const QWEN_INPAINT: &str = include_str!("assets/workflows/qwen_inpaint.json");

/// SDXL Base 文生图 / 图生图工作流（已是 ComfyUI API prompt 格式，零自定义节点）。
pub static SDXL_WORKFLOWS: &[(&str, &[&str], &str)] = &[
    ("sdxl-t2i", &["sdxl-t2i", "t2i", "文生图"], SDXL_T2I),
    ("sdxl-i2i", &["sdxl-i2i", "i2i", "图生图"], SDXL_I2I),
];

/// Z-Image-Turbo 中文文生图工作流（Comfy-Org 官方子图，8~9 步）。
pub static ZIMAGE_WORKFLOWS: &[(&str, &[&str], &str)] =
    &[("zimage-t2i", &["zimage-t2i", "t2i", "文生图"], ZIMAGE_T2I)];

/// Qwen-Image-Edit-2511 中文指令改图 / 局部重绘工作流。
pub static QWEN_EDIT_WORKFLOWS: &[(&str, &[&str], &str)] = &[
    (
        "qwen-edit",
        &["qwen-edit", "edit", "t2i", "i2i", "图生图"],
        QWEN_EDIT,
    ),
    (
        "qwen-inpaint",
        &["qwen-inpaint", "inpaint", "局部重绘", "mask"],
        QWEN_INPAINT,
    ),
];

/// 工作流包：按 `model_hint` 子串匹配模型，声明工作流集合与正文格式。
pub struct WorkflowPack {
    /// 模型名子串（空串 = 兜底包）。
    pub model_hint: &'static str,
    pub workflows: &'static [(&'static str, &'static [&'static str], &'static str)],
    /// true = 正文即 ComfyUI API prompt；false = 新版 UI 图，需 `/object_info` 转换。
    pub api_format: bool,
}

/// 全部内置工作流包（单一真相源；新增通用 ComfyUI 模型只加一条）。
pub static WORKFLOW_PACKS: &[WorkflowPack] = &[
    WorkflowPack {
        model_hint: "qwen-image-edit",
        workflows: QWEN_EDIT_WORKFLOWS,
        api_format: true,
    },
    WorkflowPack {
        model_hint: "z-image",
        workflows: ZIMAGE_WORKFLOWS,
        api_format: true,
    },
    WorkflowPack {
        model_hint: "sdxl",
        workflows: SDXL_WORKFLOWS,
        api_format: true,
    },
    WorkflowPack {
        model_hint: "",
        workflows: H3_WORKFLOWS,
        api_format: false,
    },
];

fn pack_for_model(model_id: &str) -> &'static WorkflowPack {
    let lower = model_id.trim().to_ascii_lowercase();
    WORKFLOW_PACKS
        .iter()
        .find(|p| !p.model_hint.is_empty() && lower.contains(p.model_hint))
        .unwrap_or_else(|| WORKFLOW_PACKS.last().expect("至少有一个兜底工作流包"))
}

fn select_in_pack(pack: &'static WorkflowPack, key: &str) -> Option<&'static str> {
    pack.workflows
        .iter()
        .find(|(id, aliases, _)| *id == key || aliases.contains(&key))
        .map(|(id, _, _)| *id)
}

fn find_in_all_packs(
    workflow_id: &str,
) -> Option<(&'static WorkflowPack, &'static str, &'static str)> {
    let key = workflow_id.trim().to_ascii_lowercase();
    for pack in WORKFLOW_PACKS {
        for (id, aliases, body) in pack.workflows {
            if *id == key || aliases.contains(&key.as_str()) {
                return Some((pack, id, body));
            }
        }
    }
    None
}

const WIDGET_TYPES: &[&str] = &["INT", "FLOAT", "STRING", "BOOLEAN"];

/// 中文界面本地化 COMBO 显示值 → 内部枚举值。
const LOCALIZED_COMBO_ALIASES: &[(&str, &str)] = &[
    ("首帧优先", "first"),
    ("末帧优先", "last"),
    ("按文件名", "filename"),
    ("按序号", "index"),
    ("通用", "none"),
    ("匹配参考图", "match"),
    ("1K 面积（约1MP）", "1k"),
    ("1.5K 面积（约1.5MP）", "1.5k"),
    ("2K 面积（约2MP）", "2k"),
    ("原图尺寸", "original"),
];

/// 按 `model_id` 与可选 `workflow` 选择工作流包内的一条工作流。
///
/// 显式 `workflow` 跨全部包查找（兼容只传 `t2i`/`i2i` 短名）；未指定时
/// 按模型所属包选默认工作流，保证 SDXL 与 MiniMax-H3 零串台。
pub fn select_workflow(model_id: &str, workflow: Option<&str>) -> &'static str {
    let key = workflow.unwrap_or("").trim().to_ascii_lowercase();
    let pack = pack_for_model(model_id);
    if !key.is_empty() {
        // 先在所属模型包内匹配（避免短别名 `i2i` 误选其它模型的包）
        if let Some(id) = select_in_pack(pack, &key) {
            return id;
        }
        let prefixed = format!("{}-{}", pack.model_hint, key);
        if let Some(id) = select_in_pack(pack, &prefixed) {
            return id;
        }
        // 跨包显式完整 ID（兼容 h3-easy / sdxl-t2i）
        if let Some((_, id, _)) = find_in_all_packs(&key) {
            return id;
        }
    }
    let model = model_id.trim().to_ascii_lowercase();
    if !pack.api_format {
        // MiniMax-H3 7 条作者工作流
        if model.contains("easy") {
            return "h3-easy";
        } else if model.contains("cinematic") || model.contains("电影") {
            return "h3-cinematic";
        } else if model.contains("ref2va") || model.contains("多参") {
            return "h3-ref2va";
        } else if model.contains("t8-8step") {
            return "h3-t8-8step";
        } else if model.contains("t8-4step") {
            return "h3-t8-4step";
        } else if model.contains("i2v") || model.contains("图生") {
            return "h3-i2v";
        } else {
            return "h3-t2v";
        }
    }
    // 通用 API format 包：按模型名/别名选局部重绘、图生或文生
    if model.contains("inpaint") || model.contains("重绘") || model.contains("mask") {
        if let Some(id) = select_in_pack(pack, "inpaint") {
            return id;
        }
    }
    if model.contains("i2i") || model.contains("图生") || model.contains("edit") {
        if let Some(id) = select_in_pack(pack, "i2i").or_else(|| select_in_pack(pack, "inpaint")) {
            return id;
        }
    }
    pack.workflows
        .first()
        .map(|(id, _, _)| *id)
        .unwrap_or("sdxl-t2i")
}

/// 按 workflow_id 取内嵌 JSON 正文（跨全部工作流包）。
pub fn workflow_json(workflow_id: &str) -> MnResult<&'static str> {
    find_in_all_packs(workflow_id)
        .map(|(_, _, body)| body)
        .ok_or_else(|| {
            let all: Vec<&str> = WORKFLOW_PACKS
                .iter()
                .flat_map(|p| p.workflows.iter().map(|(id, _, _)| *id))
                .collect();
            MnError::bad_request(format!(
                "未知工作流 `{workflow_id}`。可用：{}",
                all.join(", ")
            ))
        })
}

/// 按 `model_id` 与 `workflow_id` 取所属工作流包（供提交入口分派 UI/API 格式）。
pub fn pack_for_workflow(workflow_id: &str) -> Option<&'static WorkflowPack> {
    find_in_all_packs(workflow_id).map(|(pack, _, _)| pack)
}

/* ------------------------------------------------------------------ UI → API 转换 */

type Origin = (u64, usize);
type BypassMap = HashMap<Origin, Origin>;

fn as_u64(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_i64().and_then(|i| u64::try_from(i).ok()))
}

fn is_widget(spec: &Value) -> bool {
    let Some(arr) = spec.as_array() else {
        return false;
    };
    arr.first().is_some_and(|first| {
        first.is_array() || first.as_str().is_some_and(|s| WIDGET_TYPES.contains(&s))
    })
}

fn is_autogrow(spec: &Value) -> bool {
    let Some(arr) = spec.as_array() else {
        return false;
    };
    arr.len() >= 2
        && (arr[0].as_str() == Some("COMFY_AUTOGROW_V3")
            || arr[1]
                .as_object()
                .is_some_and(|o| o.contains_key("template")))
}

fn combo_options(spec: &Value) -> Option<Vec<String>> {
    let arr = spec.as_array()?;
    let first = arr.first()?;
    let opts = if let Some(list) = first.as_array() {
        list
    } else {
        arr.get(1)
            .and_then(|v| v.get("options"))
            .and_then(Value::as_array)?
    };
    Some(
        opts.iter()
            .map(|o| {
                o.get("key")
                    .and_then(Value::as_str)
                    .or_else(|| o.as_str())
                    .unwrap_or("")
                    .to_string()
            })
            .collect(),
    )
}

fn normalize_widget_value(spec: &Value, val: &Value) -> Value {
    let Some(opts) = combo_options(spec) else {
        return val.clone();
    };
    let Some(s) = val.as_str() else {
        return val.clone();
    };
    if opts.iter().any(|o| o == s) {
        return val.clone();
    }
    // 只在「空格 + 破折号 + 空格」处切分（与 Python re.split(r"\s+[—–-]\s+") 一致）
    let head = split_combo_head(s.trim());
    if opts.iter().any(|o| o == head) {
        return Value::String(head.to_string());
    }
    if let Some((_, alias)) = LOCALIZED_COMBO_ALIASES
        .iter()
        .find(|(zh, _)| *zh == s.trim())
    {
        if opts.iter().any(|o| o == alias) {
            return Value::String((*alias).to_string());
        }
    }
    if opts.iter().any(|o| o.eq_ignore_ascii_case(s.trim())) {
        return Value::String(s.trim().to_ascii_lowercase());
    }
    let default = arr_get_default(spec);
    if let Some(d) = default {
        if opts.iter().any(|o| o == &d) {
            return Value::String(d);
        }
    }
    val.clone()
}

fn split_combo_head(s: &str) -> &str {
    let mut prev_ws = false;
    for (idx, ch) in s.char_indices() {
        if prev_ws && matches!(ch, '-' | '—' | '–') {
            let rest = &s[idx + ch.len_utf8()..];
            if rest.chars().next().is_some_and(char::is_whitespace) {
                return s[..idx].trim_end();
            }
        }
        prev_ws = ch.is_whitespace();
    }
    s
}

fn arr_get_default(spec: &Value) -> Option<String> {
    spec.as_array()
        .and_then(|a| a.get(1))
        .and_then(|v| v.get("default"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn build_bypass_map(nodes: &HashMap<u64, &Value>, links: &HashMap<u64, &Value>) -> BypassMap {
    let mut map = BypassMap::new();
    for (&nid, &n) in nodes {
        if n.get("mode").and_then(as_u64).unwrap_or(0) != 4 {
            continue;
        }
        let outputs = n
            .get("outputs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let inputs = n
            .get("inputs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for (i, o) in outputs.iter().enumerate() {
            let oname = o.get("name").and_then(Value::as_str);
            for inp in &inputs {
                if inp.get("name").and_then(Value::as_str) == oname {
                    if let Some(lid) = inp.get("link").and_then(as_u64) {
                        if let Some(l) = links.get(&lid) {
                            if let (Some(src), Some(slot)) =
                                (l.get(1).and_then(as_u64), l.get(2).and_then(as_u64))
                            {
                                map.insert((nid, i), (src, slot as usize));
                                break;
                            }
                        }
                    }
                }
            }
        }
        if !map.contains_key(&(nid, 0)) && inputs.len() == 1 && outputs.len() == 1 {
            if let Some(lid) = inputs[0].get("link").and_then(as_u64) {
                if let Some(l) = links.get(&lid) {
                    if let (Some(src), Some(slot)) =
                        (l.get(1).and_then(as_u64), l.get(2).and_then(as_u64))
                    {
                        map.insert((nid, 0), (src, slot as usize));
                    }
                }
            }
        }
    }
    map
}

fn resolve_origin(origin: Origin, bypass: &BypassMap) -> Origin {
    let mut key = origin;
    let mut seen = HashSet::new();
    while let Some(&next) = bypass.get(&key) {
        if !seen.insert(key) {
            return origin;
        }
        key = next;
    }
    key
}

/// 将新版前端 UI 工作流转换为可执行 API prompt（与 Python `ui_to_api` 等价）。
pub fn ui_to_api(doc: &Value, oi: &Value) -> (Value, Vec<String>) {
    let mut issues = Vec::new();
    let nodes_arr = doc
        .get("nodes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut nodes: HashMap<u64, &Value> = HashMap::new();
    for n in &nodes_arr {
        if let Some(id) = n.get("id").and_then(as_u64) {
            nodes.insert(id, n);
        }
    }
    let mut links: HashMap<u64, &Value> = HashMap::new();
    for l in doc
        .get("links")
        .and_then(Value::as_array)
        .into_iter()
        .flat_map(|a| a.iter())
    {
        if let Some(id) = l.get(0).and_then(as_u64) {
            links.insert(id, l);
        }
    }
    let bypass = build_bypass_map(&nodes, &links);

    let active: HashSet<u64> = nodes
        .iter()
        .filter(|(_, n)| {
            let t = n.get("type").and_then(Value::as_str).unwrap_or("");
            let mode = n.get("mode").and_then(as_u64).unwrap_or(0);
            t != "Note" && t != "MarkdownNote" && mode != 2 && mode != 4
        })
        .map(|(id, _)| *id)
        .collect();

    // 输出节点反向可达剪枝
    let out_ids: Vec<u64> = active
        .iter()
        .copied()
        .filter(|id| {
            let t = nodes
                .get(id)
                .and_then(|n| n.get("type"))
                .and_then(Value::as_str)
                .unwrap_or("");
            oi.get(t)
                .and_then(|v| v.get("output_node"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
        .collect();
    let mut keep = HashSet::new();
    let mut stack = out_ids;
    while let Some(nid) = stack.pop() {
        if !keep.insert(nid) {
            continue;
        }
        let Some(n) = nodes.get(&nid) else { continue };
        for sub in n
            .get("inputs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(lid) = sub.get("link").and_then(as_u64) {
                if let Some(l) = links.get(&lid) {
                    if let Some(src) = l.get(1).and_then(as_u64) {
                        let resolved = resolve_origin((src, 0), &bypass).0;
                        if active.contains(&resolved) {
                            stack.push(resolved);
                        }
                    }
                }
            }
        }
    }

    let mut api = Map::new();
    // 按节点 id 升序输出，保证结果稳定可测
    let mut sorted_ids: Vec<u64> = keep.iter().copied().collect();
    sorted_ids.sort_unstable();
    for nid in sorted_ids {
        let Some(n) = nodes.get(&nid) else { continue };
        let t = n.get("type").and_then(Value::as_str).unwrap_or("");
        if t == "Note" || t == "MarkdownNote" {
            continue;
        }
        let Some(info) = oi.get(t) else {
            issues.push(format!("MISSING_TYPE {nid} {t}"));
            continue;
        };
        let order_info = info.get("input_order");
        let req = info.pointer("/input/required").and_then(Value::as_object);
        let opt = info.pointer("/input/optional").and_then(Value::as_object);
        let mut specs: HashMap<String, Value> = HashMap::new();
        if let Some(m) = req {
            for (k, v) in m {
                specs.insert(k.clone(), v.clone());
            }
        }
        if let Some(m) = opt {
            for (k, v) in m {
                specs.insert(k.clone(), v.clone());
            }
        }
        let mut order: Vec<String> = Vec::new();
        for section in ["required", "optional"] {
            if let Some(list) = order_info
                .and_then(|o| o.get(section))
                .and_then(Value::as_array)
            {
                for v in list {
                    if let Some(s) = v.as_str() {
                        order.push(s.to_string());
                    }
                }
            }
        }
        if order.is_empty() {
            let mut keys: Vec<String> = specs.keys().cloned().collect();
            keys.sort();
            order = keys;
        }

        let node_inputs = n
            .get("inputs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut in_map: HashMap<String, &Value> = HashMap::new();
        for inp in &node_inputs {
            if let Some(name) = inp.get("name").and_then(Value::as_str) {
                in_map.insert(name.to_string(), inp);
            }
        }
        let named = n
            .get("widgets_values_named")
            .and_then(Value::as_object)
            .or_else(|| n.get("widgets_values").and_then(Value::as_object));
        let wv: Vec<Value> = n
            .get("widgets_values")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut pos_values: HashMap<String, Value> = HashMap::new();
        if named.is_none() {
            for (i, k) in order.iter().enumerate() {
                if i < wv.len()
                    && (specs.get(k).is_some_and(is_widget)
                        || in_map
                            .get(k)
                            .and_then(|v| v.get("widget"))
                            .is_some_and(|w| !w.is_null()))
                {
                    pos_values.insert(k.clone(), wv[i].clone());
                }
            }
        }

        let mut api_in = Map::new();
        for k in &order {
            let spec = specs.get(k).cloned().unwrap_or(Value::Null);
            let inp = in_map.get(k).copied();
            let lid = inp.and_then(|v| v.get("link")).and_then(as_u64);

            // Autogrow 组：扁平键 "values.a" / "values.b" ...
            if is_autogrow(&spec) {
                let mut found = 0usize;
                for sub in &node_inputs {
                    let sname = sub.get("name").and_then(Value::as_str).unwrap_or("");
                    if !sname.starts_with(&format!("{k}.")) {
                        continue;
                    }
                    if let Some(slink) = sub.get("link").and_then(as_u64) {
                        if let Some(l) = links.get(&slink) {
                            if let Some(src) = l.get(1).and_then(as_u64) {
                                let resolved = resolve_origin((src, 0), &bypass);
                                if active.contains(&resolved.0) {
                                    api_in.insert(sname.to_string(), json_link(resolved));
                                    found += 1;
                                    continue;
                                }
                            }
                        }
                    }
                    if let Some(val) = named.and_then(|m| m.get(sname)) {
                        api_in.insert(sname.to_string(), val.clone());
                        found += 1;
                    }
                }
                if found == 0 && req.is_some_and(|m| m.contains_key(k)) {
                    issues.push(format!("MISSING_AUTOGROW {nid} {t}.{k}"));
                }
                continue;
            }

            if let Some(l) = lid.and_then(|id| links.get(&id)) {
                if let Some(src) = l.get(1).and_then(as_u64) {
                    let resolved = resolve_origin((src, 0), &bypass);
                    if active.contains(&resolved.0) {
                        api_in.insert(k.clone(), json_link(resolved));
                    } else if req.is_some_and(|m| m.contains_key(k)) {
                        issues.push(format!("UNRESOLVED_LINK {nid} {t}.{k}"));
                    } else if let Some(val) = named.and_then(|m| m.get(k)) {
                        if !pos_values.contains_key(k) {
                            api_in.insert(k.clone(), normalize_widget_value(&spec, val));
                        }
                    }
                    continue;
                }
            }

            if let Some(val) = named.and_then(|m| m.get(k)) {
                api_in.insert(k.clone(), normalize_widget_value(&spec, val));
            } else if let Some(val) = pos_values.get(k) {
                api_in.insert(k.clone(), normalize_widget_value(&spec, val));
            } else if is_widget(&spec)
                || inp.is_some_and(|v| v.get("widget").is_some_and(|w| !w.is_null()))
            {
                if req.is_some_and(|m| m.contains_key(k)) {
                    issues.push(format!("MISSING_WIDGET {nid} {t}.{k}"));
                }
            } else if req.is_some_and(|m| m.contains_key(k)) {
                issues.push(format!("MISSING_REQUIRED {nid} {t}.{k}"));
            }
        }
        let mut node_obj = Map::new();
        node_obj.insert("class_type".into(), Value::String(t.to_string()));
        node_obj.insert("inputs".into(), Value::Object(api_in));
        api.insert(nid.to_string(), Value::Object(node_obj));
    }
    let has_output = api.values().any(|v| {
        v.get("class_type")
            .and_then(Value::as_str)
            .and_then(|t| oi.get(t))
            .and_then(|i| i.get("output_node"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    });
    if !has_output {
        issues.push("NO_OUTPUT_NODE".into());
    }
    (Value::Object(api), issues)
}

/// ComfyUI API 连线格式：`[node_id 字符串, slot 数字]`。
fn json_link(origin: Origin) -> Value {
    Value::Array(vec![
        Value::String(origin.0.to_string()),
        Value::from(origin.1),
    ])
}

/// 帧数公式：17n+5 @24fps，5/10/15s → 124/243/362 帧。
pub fn frame_count(duration_sec: f32) -> u32 {
    let n = (duration_sec * 24.0).round().max(5.0) as u32;
    n + (5 - (n % 17)) % 17
}

/// 内存级时长归一化：只改时长控件，不触碰步数/模型/LoRA/采样器。
pub fn normalize_duration(api: &mut Value, duration_sec: f32) -> (u32, Vec<String>) {
    let frames = frame_count(duration_sec);
    let mut changed = Vec::new();
    if let Some(nodes) = api.as_object_mut() {
        for (nid, node) in nodes.iter_mut() {
            let t = node
                .get("class_type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let Some(ins) = node.get_mut("inputs").and_then(Value::as_object_mut) else {
                continue;
            };
            if t == "PrimitiveFloat" {
                for (k, v) in ins.iter_mut() {
                    if is_number(v) {
                        *v = Value::from(duration_sec);
                        changed.push(format!("{nid}:{t}.{k}={duration_sec}"));
                    }
                }
            }
            if let Some(v) = ins.get_mut("length") {
                if is_number(v) {
                    *v = Value::from(frames);
                    changed.push(format!("{nid}:{t}.length={frames}"));
                }
            }
            for k in ["duration", "video_length", "seconds"] {
                if let Some(v) = ins.get_mut(k) {
                    if is_number(v) {
                        *v = Value::from(duration_sec);
                        changed.push(format!("{nid}:{t}.{k}={duration_sec}"));
                    }
                }
            }
        }
    }
    (frames, changed)
}

fn is_number(v: &Value) -> bool {
    v.is_i64() || v.is_u64() || v.is_f64()
}

/* ------------------------------------------------------------------ L1 控件注入 */

fn inject_l1_controls(
    api: &mut Value,
    req: &GenerationRequest,
    first: Option<&str>,
    last: Option<&str>,
) {
    let Some(nodes) = api.as_object_mut() else {
        return;
    };
    let mut sorted: Vec<String> = nodes.keys().cloned().collect();
    sorted.sort_by_key(|k| k.parse::<u64>().unwrap_or(u64::MAX));
    let mut prompt_done = false;
    let mut negative_done = false;
    let mut first_done = false;
    let mut last_done = false;

    for nid in &sorted {
        let Some(node) = nodes.get_mut(nid) else {
            continue;
        };
        let t = node
            .get("class_type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let Some(ins) = node.get_mut("inputs").and_then(Value::as_object_mut) else {
            continue;
        };
        for (k, v) in ins.iter_mut() {
            if v.is_array() {
                // 连接输入不可覆盖
                continue;
            }
            if t == "MiniMaxH3Easy" && k == "prompt" && !prompt_done && v.is_string() {
                *v = Value::String(req.prompt.clone());
                prompt_done = true;
                continue;
            }
            if t == "PrimitiveStringMultiline" && v.is_string() {
                if !prompt_done {
                    *v = Value::String(req.prompt.clone());
                    prompt_done = true;
                } else if !negative_done {
                    if let Some(neg) = req.negative_prompt.as_deref() {
                        *v = Value::String(neg.to_string());
                    }
                    negative_done = true;
                }
                continue;
            }
            if t == "LoadImage" && k == "image" && v.is_string() {
                if let Some(f) = first {
                    if !first_done {
                        *v = Value::String(f.to_string());
                        first_done = true;
                        continue;
                    }
                }
                if let Some(l) = last {
                    if !last_done {
                        *v = Value::String(l.to_string());
                        last_done = true;
                    }
                }
                continue;
            }
            if (k == "seed" || k == "noise_seed") && req.seed != 0 && is_number(v) {
                *v = Value::from(req.seed);
            }
        }
    }
}

/* ------------------------------------------------------------------ 提交入口 */

/// 取 `/object_info`、执行 UI→API 转换、时长归一化与 L1 控件注入。
pub fn build_prompt(
    base_url: &str,
    workflow_id: &str,
    req: &GenerationRequest,
    first: Option<&str>,
    last: Option<&str>,
) -> MnResult<Value> {
    let body = workflow_json(workflow_id)?;
    let doc: Value = serde_json::from_str(body)
        .map_err(|e| MnError::bad_request(format!("内嵌工作流 {workflow_id} JSON 损坏：{e}")))?;
    let (status, oi_bytes) = comfyui_proxy::http_get_local(base_url, "/object_info")?;
    if status != 200 {
        return Err(MnError::bad_request(format!(
            "ComfyUI /object_info 返回 HTTP {status}，无法转换作者工作流"
        )));
    }
    let oi: Value = serde_json::from_slice(&oi_bytes)
        .map_err(|e| MnError::bad_request(format!("ComfyUI /object_info JSON 解析失败：{e}")))?;
    let (mut api, issues) = ui_to_api(&doc, &oi);
    let fatal: Vec<&String> = issues
        .iter()
        .filter(|i| i.starts_with("MISSING_TYPE") || i.starts_with("NO_OUTPUT_NODE"))
        .collect();
    if !fatal.is_empty() {
        return Err(MnError::bad_request(format!(
            "工作流 {workflow_id} 与当前 ComfyUI 节点不匹配：{fatal:?}"
        )));
    }
    let duration = if req.duration_seconds > 0.0 {
        req.duration_seconds.clamp(5.0, 15.0)
    } else {
        5.0
    };
    let (frames, _) = normalize_duration(&mut api, duration);
    inject_l1_controls(&mut api, req, first, last);
    eprintln!(
        "[h3-workflow] {} → {frames} 帧 @24fps（{} 节点，非致命提示 {} 项）",
        workflow_id,
        api.as_object().map(|m| m.len()).unwrap_or(0),
        issues.len()
    );
    Ok(api)
}

/// 通用 API-format 工作流控件注入（SDXL 等标准节点图）：无需 `/object_info` 转换。
fn inject_api_controls(api: &mut Value, req: &GenerationRequest, first: Option<&str>) {
    let Some(nodes) = api.as_object_mut() else {
        return;
    };
    let mut sorted: Vec<String> = nodes.keys().cloned().collect();
    sorted.sort_by_key(|k| k.parse::<u64>().unwrap_or(u64::MAX));
    let (mut w, mut h) = req.image_size();
    w = w.clamp(512, 2048) / 8 * 8;
    h = h.clamp(512, 2048) / 8 * 8;
    let mask = req.mask.as_deref();
    let mut clip_seen = 0u32;
    let mut qwen_edit_seen = 0u32;
    let mut first_done = false;
    let mut mask_done = false;
    for nid in &sorted {
        let Some(node) = nodes.get_mut(nid) else {
            continue;
        };
        let Some(class_type) = node
            .get("class_type")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            continue;
        };
        let Some(ins) = node.get_mut("inputs").and_then(Value::as_object_mut) else {
            continue;
        };
        match class_type.as_str() {
            "CLIPTextEncode" => {
                // 标准 CLIPTextEncode：SDXL 双节点（正/负），Z-Image 单节点（仅正向）
                if ins.get("clip").is_some() {
                    clip_seen += 1;
                    let text = if clip_seen == 1 {
                        req.prompt.clone()
                    } else {
                        req.negative_prompt.clone().unwrap_or_default()
                    };
                    ins.insert("text".into(), Value::String(text));
                }
            }
            "TextEncodeQwenImageEditPlus" => {
                // Qwen-Image-Edit 双节点：第一条正向指令、第二条负向
                qwen_edit_seen += 1;
                let text = if qwen_edit_seen == 1 {
                    req.prompt.clone()
                } else {
                    req.negative_prompt.clone().unwrap_or_default()
                };
                ins.insert("prompt".into(), Value::String(text));
            }
            "EmptyLatentImage" | "EmptySD3LatentImage" => {
                ins.insert("width".into(), Value::from(w));
                ins.insert("height".into(), Value::from(h));
            }
            "KSampler" => {
                if req.seed != 0 {
                    ins.insert("seed".into(), Value::from(req.seed));
                }
                if let Some(steps) = req.steps {
                    if steps > 0 {
                        ins.insert("steps".into(), Value::from(steps.clamp(1, 60)));
                    }
                }
            }
            "LoadImage" => {
                let placeholder = ins.get("image").and_then(Value::as_str).unwrap_or("");
                if placeholder == "__MASK__" {
                    if let Some(m) = mask {
                        if !mask_done {
                            ins.insert("image".into(), Value::String(m.to_string()));
                            mask_done = true;
                        }
                    }
                } else if let Some(image) = first {
                    if !first_done {
                        ins.insert("image".into(), Value::String(image.to_string()));
                        first_done = true;
                    }
                }
            }
            _ => {}
        }
    }
}

/// 按工作流包格式分派：H3 UI 图走 `/object_info` 转换；API-format 包直接注入控件。
pub fn build_prompt_for(
    base_url: &str,
    workflow_id: &str,
    req: &GenerationRequest,
    first: Option<&str>,
    last: Option<&str>,
) -> MnResult<Value> {
    let pack = pack_for_workflow(workflow_id)
        .ok_or_else(|| MnError::bad_request(format!("未知工作流包所属工作流：{workflow_id}")))?;
    if pack.api_format {
        let body = workflow_json(workflow_id)?;
        let mut api: Value = serde_json::from_str(body).map_err(|e| {
            MnError::bad_request(format!("内嵌工作流 {workflow_id} JSON 损坏：{e}"))
        })?;
        inject_api_controls(&mut api, req, first);
        eprintln!("[comfyui-workflow] {workflow_id} → API prompt 注入完成");
        return Ok(api);
    }
    build_prompt(base_url, workflow_id, req, first, last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_seven_author_workflows_are_embedded_and_parseable() {
        assert_eq!(H3_WORKFLOWS.len(), 7);
        for (id, _, body) in H3_WORKFLOWS {
            let doc: Value = serde_json::from_str(body)
                .unwrap_or_else(|e| panic!("工作流 {id} JSON 解析失败：{e}"));
            assert!(
                doc.get("nodes").is_some_and(Value::is_array),
                "{id} 缺少 nodes"
            );
            assert!(
                doc.get("links").is_some_and(Value::is_array),
                "{id} 缺少 links"
            );
        }
    }

    #[test]
    fn frame_count_matches_17n_plus_5() {
        assert_eq!(frame_count(5.0), 124);
        assert_eq!(frame_count(10.0), 243);
        assert_eq!(frame_count(15.0), 362);
    }

    #[test]
    fn select_workflow_by_id_and_model() {
        assert_eq!(select_workflow("minimax-h3", Some("h3-easy")), "h3-easy");
        assert_eq!(select_workflow("minimax-h3-easy", None), "h3-easy");
        assert_eq!(select_workflow("minimax-h3-t8-4step", None), "h3-t8-4step");
        assert_eq!(select_workflow("minimax-h3", None), "h3-t2v");
    }

    #[test]
    fn sdxl_workflow_pack_selects_t2i_and_i2i() {
        assert_eq!(select_workflow("sdxl-base", None), "sdxl-t2i");
        assert_eq!(select_workflow("sdxl-base-i2i", None), "sdxl-i2i");
        assert_eq!(select_workflow("sdxl-base", Some("i2i")), "sdxl-i2i");
        assert_eq!(select_workflow("minimax-h3", Some("h3-t2v")), "h3-t2v");
        for (id, _, body) in SDXL_WORKFLOWS {
            let v: Value = serde_json::from_str(body).unwrap();
            assert!(v.is_object(), "{id} 应为 API prompt 格式");
        }
    }

    #[test]
    fn inject_api_controls_fills_sdxl_prompt_and_size() {
        let body = workflow_json("sdxl-t2i").unwrap();
        let mut api: Value = serde_json::from_str(body).unwrap();
        let mut req = GenerationRequest::from_image(
            "a red fox".into(),
            Some("blurry".into()),
            "896x1152".into(),
            99,
            28,
        );
        req.steps = Some(28);
        inject_api_controls(&mut api, &req, None);
        assert_eq!(api["2"]["inputs"]["text"], "a red fox");
        assert_eq!(api["3"]["inputs"]["text"], "blurry");
        assert_eq!(api["4"]["inputs"]["width"], 896);
        assert_eq!(api["4"]["inputs"]["height"], 1152);
        assert_eq!(api["5"]["inputs"]["seed"], 99);
        assert_eq!(api["5"]["inputs"]["steps"], 28);

        let mut i2i: Value = serde_json::from_str(workflow_json("sdxl-i2i").unwrap()).unwrap();
        inject_api_controls(&mut i2i, &req, Some("mangosteen_i2v_first.png"));
        assert_eq!(i2i["4"]["inputs"]["image"], "mangosteen_i2v_first.png");
        assert_eq!(i2i["6"]["inputs"]["denoise"], 0.55);
    }

    #[test]
    fn batch_two_workflow_packs_are_isolated_and_inject_controls() {
        assert_eq!(select_workflow("z-image-turbo", None), "zimage-t2i");
        assert_eq!(select_workflow("qwen-image-edit-2511", None), "qwen-edit");
        assert_eq!(
            select_workflow("qwen-image-edit-2511", Some("inpaint")),
            "qwen-inpaint"
        );
        assert_eq!(
            select_workflow("qwen-image-edit-2511", Some("i2i")),
            "qwen-edit"
        );
        assert_eq!(select_workflow("sdxl-base", Some("i2i")), "sdxl-i2i");
        assert_eq!(select_workflow("minimax-h3", Some("h3-t2v")), "h3-t2v");

        let mut zreq =
            GenerationRequest::from_image("一张中文海报".into(), None, "1024x1024".into(), 7, 9);
        zreq.steps = None; // 保留作者 9 步配方
        let mut zapi: Value = serde_json::from_str(workflow_json("zimage-t2i").unwrap()).unwrap();
        inject_api_controls(&mut zapi, &zreq, None);
        assert_eq!(zapi["4"]["inputs"]["text"], "一张中文海报");
        assert_eq!(zapi["8"]["inputs"]["seed"], 7);
        assert_eq!(zapi["8"]["inputs"]["steps"], 9);
        assert_eq!(zapi["10"]["class_type"], "SaveImage");

        let mut qreq = GenerationRequest::from_image(
            "把蓝色背景换成海边日落".into(),
            Some("模糊".into()),
            "1024x1024".into(),
            42,
            20,
        );
        qreq.mask = Some("mangosteen_mask.png".into());
        let mut qapi: Value = serde_json::from_str(workflow_json("qwen-inpaint").unwrap()).unwrap();
        inject_api_controls(&mut qapi, &qreq, Some("mangosteen_i2v_first.png"));
        assert_eq!(qapi["7"]["inputs"]["prompt"], "把蓝色背景换成海边日落");
        assert_eq!(qapi["8"]["inputs"]["prompt"], "模糊");
        assert_eq!(qapi["4"]["inputs"]["image"], "mangosteen_i2v_first.png");
        assert_eq!(qapi["15"]["inputs"]["image"], "mangosteen_mask.png");
        assert_eq!(qapi["17"]["class_type"], "SaveImage");
        assert_eq!(
            qapi["9"]["inputs"]["reference_latents_method"],
            "index_timestep_zero"
        );
        assert_eq!(
            qapi["10"]["inputs"]["reference_latents_method"],
            "index_timestep_zero"
        );
        assert!(qapi["12"]["inputs"].get("enabled").is_none());
    }

    #[test]
    fn normalize_duration_updates_all_duration_controls() {
        let mut api = serde_json::json!({
            "1": {"class_type": "PrimitiveFloat", "inputs": {"value": 5.0}},
            "2": {"class_type": "MiniMaxH3Easy", "inputs": {"seconds": 5.0}},
            "3": {"class_type": "CreateVideo", "inputs": {"length": 124, "fps": 24}},
            "4": {"class_type": "KSampler", "inputs": {"steps": 20}}
        });
        let (frames, _) = normalize_duration(&mut api, 10.0);
        assert_eq!(frames, 243);
        assert_eq!(api["1"]["inputs"]["value"], 10.0);
        assert_eq!(api["2"]["inputs"]["seconds"], 10.0);
        assert_eq!(api["3"]["inputs"]["length"], 243);
        assert_eq!(api["3"]["inputs"]["fps"], 24);
        assert_eq!(api["4"]["inputs"]["steps"], 20);
    }

    #[test]
    fn ui_to_api_respects_order_links_bypass_and_localized_combo() {
        let ui = serde_json::json!({
            "nodes": [
                {"id": 1, "type": "PrimitiveFloat", "mode": 0,
                 "widgets_values_named": {"value": 5.0}, "inputs": [], "outputs": [{"name": "FLOAT"}]},
                {"id": 2, "type": "Note", "mode": 0, "inputs": [], "outputs": []},
                {"id": 3, "type": "BypassNode", "mode": 4,
                 "inputs": [{"name": "a", "link": 10}], "outputs": [{"name": "a"}]},
                {"id": 4, "type": "Consumer", "mode": 0,
                 "inputs": [{"name": "a", "link": 11}], "widgets_values_named": {"mode": "首帧优先"}}
            ],
            "links": [[10, 1, 0, 3, 0, "FLOAT"], [11, 3, 0, 4, 0, "FLOAT"]]
        });
        let oi = serde_json::json!({
            "PrimitiveFloat": {"output_node": false,
                "input": {"required": {"value": ["FLOAT", {"default": 5.0}]}},
                "input_order": {"required": ["value"], "optional": []}},
            "BypassNode": {"output_node": false, "input": {"required": {"a": ["FLOAT", {}]}},
                "input_order": {"required": ["a"], "optional": []}},
            "Consumer": {"output_node": true,
                "input": {"required": {"a": ["FLOAT", {}]},
                          "optional": {"mode": [["first", "last"], {"default": "first"}]}},
                "input_order": {"required": ["a"], "optional": ["mode"]}}
        });
        let (api, issues) = ui_to_api(&ui, &oi);
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(api["4"]["inputs"]["a"], serde_json::json!(["1", 0]));
        assert_eq!(api["4"]["inputs"]["mode"], "first");
        assert!(api.get("2").is_none(), "Note 节点应被剪枝");
        assert!(api.get("3").is_none(), "bypass 节点应被剪枝");
    }
}
