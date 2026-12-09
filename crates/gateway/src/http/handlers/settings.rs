//! 配置读写处理器（`/api/settings`）。
//!
//! 归属：第二层 API Server。处理器通过 `pub(crate)` 字段访问网关状态，
//! 对外行为与拆分前完全一致。

use crate::http::request::percent_decode_path;
use crate::http::server::*;
use crate::openai::ErrorResponse;

impl GatewayServer {
    /// 设置页「云端节点」：列出云厂商托管的全部实例（含已关机）。
    pub(crate) fn cloud_instances_list(&self) -> Response {
        let gw = self.gateway.as_ref();
        let list: Vec<serde_json::Value> = gw
            .cloud_instance_admin_briefs()
            .into_iter()
            .map(|x| {
                serde_json::json!({
                    "provider": x.provider,
                    "instance_id": x.instance_id,
                    "gpu_model": x.gpu_model,
                    "gpu_count": x.gpu_count,
                    "vram_bytes": x.vram_bytes,
                    "status": x.state,
                    "ssh_target": x.ssh_target,
                    "price_per_hour": x.price_per_hour,
                    "occupied_models": x.occupied_models,
                    "display_name": x.display_name,
                })
            })
            .collect();
        Response::json(200, &serde_json::json!({ "instances": list }))
    }

    /// 关机实例（停止 GPU 计费，实例与磁盘保留）。
    pub(crate) fn cloud_instance_power_off(&self, provider: &str, instance_id: &str) -> Response {
        let gw = self.gateway.as_ref();
        match gw.cloud_power_off(provider, instance_id) {
            Ok(()) => Response::json(
                200,
                &serde_json::json!({"ok": true, "instance_id": instance_id, "message": "实例已关机"}),
            ),
            Err(e) => Response::error(&e),
        }
    }

    /// 开机实例（并等待进入运行状态）。
    pub(crate) fn cloud_instance_power_on(&self, provider: &str, instance_id: &str) -> Response {
        let gw = self.gateway.as_ref();
        match gw.cloud_power_on(provider, instance_id) {
            Ok(()) => Response::json(
                200,
                &serde_json::json!({"ok": true, "instance_id": instance_id, "message": "实例已开机"}),
            ),
            Err(e) => Response::error(&e),
        }
    }

    /// 删除实例（销毁实例与磁盘，不可恢复）。
    pub(crate) fn cloud_instance_destroy(&self, provider: &str, instance_id: &str) -> Response {
        let gw = self.gateway.as_ref();
        match gw.destroy_cloud_instance(provider, instance_id) {
            Ok(errs) => {
                if errs.is_empty() {
                    Response::json(
                        200,
                        &serde_json::json!({"ok": true, "instance_id": instance_id, "message": "实例已删除"}),
                    )
                } else {
                    Response::json(
                        500,
                        &serde_json::json!({"ok": false, "instance_id": instance_id, "message": errs.join("；")}),
                    )
                }
            }
            Err(e) => Response::error(&e),
        }
    }

    pub(crate) fn get_devices(&self) -> Response {
        let gw = self.gateway.as_ref();
        let devices: Vec<serde_json::Value> = gw
            .config()
            .remote_devices
            .iter()
            .map(|d| serde_json::json!({
                "id": d.id,
                "name": d.name,
                "host": d.host,
                "port": d.port,
                "user": d.user,
                "workdir": d.workdir,
                "password_configured": !matches!(d.password, mangosteen_core::config::SecretRef::None),
            }))
            .collect();
        Response::json(200, &serde_json::json!({ "devices": devices }))
    }

    pub(crate) fn add_device(&self, req: &ParsedRequest) -> Response {
        let body: serde_json::Value = match serde_json::from_str(&req.body_str()) {
            Ok(v) => v,
            Err(e) => {
                return Response::json(
                    400,
                    &ErrorResponse::bad_request(format!("请求体不是合法 JSON：{e}"), None),
                )
            }
        };
        let mut body = body;
        let password = body
            .as_object_mut()
            .and_then(|o| o.remove("password"))
            .and_then(|v| v.as_str().map(str::to_string));
        let mut device: mangosteen_core::config::RemoteDevice = match serde_json::from_value(body) {
            Ok(v) => v,
            Err(e) => {
                return Response::json(
                    400,
                    &ErrorResponse::bad_request(format!("设备参数无效：{e}"), None),
                )
            }
        };
        if let Some(password) = password.filter(|v| !v.is_empty()) {
            device.password = mangosteen_core::config::SecretRef::Inline(password);
        }
        if device.created_at == 0 {
            device.created_at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
        }
        let device = match device.normalized() {
            Ok(v) => v,
            Err(e) => return Response::error(&e),
        };
        let (mut cfg, store) = {
            let gw = self.gateway.as_ref();
            (gw.config().as_ref().clone(), gw.config_store())
        };
        if let Some(slot) = cfg.remote_devices.iter_mut().find(|d| d.id == device.id) {
            *slot = device.clone();
        } else {
            cfg.remote_devices.push(device.clone());
        }
        if let Err(e) = cfg.validate() {
            return Response::error(&e);
        }
        match store.save(&cfg) {
            Ok(path) => {
                self.gateway.replace_config(cfg);
                Response::json(
                    200,
                    &serde_json::json!({ "ok": true, "id": device.id, "host": device.host, "port": device.port, "user": device.user, "path": path.display().to_string() }),
                )
            }
            Err(e) => Response::error(&e),
        }
    }

    pub(crate) fn test_device(&self, id: &str) -> Response {
        let id = percent_decode_path(id);
        let device = {
            let gw = self.gateway.as_ref();
            gw.config()
                .remote_devices
                .iter()
                .find(|d| d.id == id)
                .cloned()
        };
        let Some(device) = device else {
            return Response::json(404, &ErrorResponse::bad_request("设备不存在", Some("id")));
        };
        let target =
            mangosteen_orchestration::DeviceTarget::from_config(&device, "/root/mangosteen");
        match mangosteen_engine::remote::ssh_exec(&target.ssh, "true", 30) {
            Ok(_) => Response::json(
                200,
                &serde_json::json!({
                    "ok": true,
                    "message": format!("节点 {} 连接成功", device.name)
                }),
            ),
            Err(e) => Response::error(&e),
        }
    }
    pub(crate) fn remove_device(&self, id: &str) -> Response {
        let id = percent_decode_path(id);
        let (mut cfg, store) = {
            let gw = self.gateway.as_ref();
            (gw.config().as_ref().clone(), gw.config_store())
        };
        let before = cfg.remote_devices.len();
        let removed = cfg
            .remote_devices
            .iter()
            .find(|d| d.id == id)
            .map(|d| (d.id.clone(), d.host.clone()));
        cfg.remote_devices.retain(|d| d.id != id);
        if before == cfg.remote_devices.len() {
            return Response::json(404, &ErrorResponse::bad_request("设备不存在", Some("id")));
        }
        if let Err(e) = cfg.validate() {
            return Response::error(&e);
        }

        // 删除节点前先释放该节点上由本工具创建的云实例。
        //
        // 自定义节点本身是用户的机器，单纯从列表移除并不等于销毁实例；
        // 但如果这台机器上跑着我们用云 API 开出来的实例，不释放就会一直
        // 计费。这里按 device_id / 节点 IP 反查部署台账并销毁对应实例；
        // 销毁失败则中止删除，避免出现「节点没了但机器还在扣钱」。
        let destroyed = {
            let gw = self.gateway.as_ref();
            match removed.as_ref() {
                Some((device_id, host)) => {
                    match gw.destroy_instances_bound_to_device(device_id, host) {
                        Ok(list) => list,
                        Err(e) => return Response::error(&e),
                    }
                }
                None => Vec::new(),
            }
        };

        match store.save(&cfg) {
            Ok(_) => {
                self.gateway.replace_config(cfg);
                Response::json(
                    200,
                    &serde_json::json!({
                        "ok": true,
                        "id": id,
                        "destroyed_instances": destroyed,
                    }),
                )
            }
            Err(e) => Response::error(&e),
        }
    }

    pub(crate) fn get_settings(&self) -> Response {
        let cfg = {
            let gw = self.gateway.as_ref();
            gw.config()
        };

        let providers: Vec<serde_json::Value> = cfg
            .providers
            .iter()
            .map(|(name, p)| {
                serde_json::json!({
                    "name": name,
                    "driver": p.driver,
                    "enabled": p.enabled,
                    "display_name": p.display_name,
                    // 只回显凭证「形式」，绝不回显内容
                    "secret_kind": match &p.secret {
                        mangosteen_core::config::SecretRef::Env(v) => format!("env:{v}"),
                        mangosteen_core::config::SecretRef::File(f) => {
                            format!("file:{}", f.display())
                        }
                        mangosteen_core::config::SecretRef::Inline(_) => {
                            "inline:已配置".to_string()
                        }
                        mangosteen_core::config::SecretRef::None => "none:无需密钥".to_string(),
                    },
                    "secret_configured": p.secret.resolve(mangosteen_platform::paths::real_env).is_ok(),
                    // 公钥是公开标识（参与签名但不算机密），可回显；
                    // 私钥绝不回显，只给 secret_configured 状态。
                    "public_key": p.options.get("public_key"),
                })
            })
            .collect();

        Response::json(
            200,
            &serde_json::json!({
                "gateway": {
                    "host": cfg.gateway.host,
                    "port": cfg.gateway.port,
                    "require_api_key": cfg.gateway.require_api_key,
                },
                "scheduler": {
                    "local_first": false,
                    "max_fallbacks": cfg.scheduler.max_fallbacks,
                    "launch_timeout_secs": cfg.scheduler.launch_timeout_secs,
                    "max_price_per_hour": cfg.scheduler.max_price_per_hour,
                },
                "local": {
                    // 推理引擎：当前值与全部可选项（含是否已适配、所需格式）
                    "engine": cfg.local.engine.id(),
                    "engine_display": cfg.local.engine.display_name(),
                    "engine_supported": cfg.local.engine.is_supported(),
                    "engine_registered": mangosteen_engine::plugin_for_name(cfg.local.engine.id()).is_some(),
                    // registered 来自引擎静态注册表（唯一真相源）：core 的
                    // is_supported 只表示「声明支持」，插件是否真注册要看注册表。
                    // UI 只应允许选中 registered=true 的引擎，其余标灰。
                    "engines": mangosteen_core::config::InferenceEngine::all()
                        .iter()
                        .map(|e| serde_json::json!({
                            "id": e.id(),
                            "name": e.display_name(),
                            "supported": e.is_supported(),
                            "registered": mangosteen_engine::plugin_for_name(e.id()).is_some(),
                            "format": e.recommended_format(),
                            "binary": e.binary_name(),
                        }))
                        .collect::<Vec<_>>(),
                    "engine_path": cfg.local.engine_path.as_ref().map(|p| p.display().to_string()),
                    "default_context": cfg.local.default_context,
                    "min_context": cfg.local.min_context,
                    "kv_cache": cfg.local.kv_cache.as_cli_value(),
                    "batch_size": cfg.local.batch_size,
                    "allow_cpu_fallback": cfg.local.allow_cpu_fallback,
                    "allow_partial_offload": cfg.local.allow_partial_offload,
                    "auto_library_path": cfg.local.auto_library_path,
                },
                "storage": {
                    "default_source": cfg.storage.default_source,
                    "verify_hash": cfg.storage.verify_hash,
                    "max_model_bytes": cfg.storage.max_model_bytes,
                },
                "providers": providers,
                "model_sources": cfg.model_sources.keys().collect::<Vec<_>>(),
                "model_whitelist": cfg.model_whitelist.iter().map(|(id, m)| serde_json::json!({"id": id, "display_name": m.display_name, "source_spec": m.source_spec, "template": m.template})).collect::<Vec<_>>(),
            }),
        )
    }
    /// 写入设置。
    ///
    /// 只接受**白名单字段**，且写入前必须通过 `Config::validate()`。
    /// 不做「任意 TOML 覆盖」——那等于给页面一个任意配置写入口，
    /// 一旦网关被暴露到局域网就是提权面。
    pub(crate) fn put_settings(&self, req: &ParsedRequest) -> Response {
        let patch: serde_json::Value = match serde_json::from_str(&req.body_str()) {
            Ok(v) => v,
            Err(e) => {
                return Response::json(
                    400,
                    &ErrorResponse::bad_request(format!("请求体不是合法 JSON：{e}"), None),
                )
            }
        };

        let (mut cfg, store) = {
            let gw = self.gateway.as_ref();
            (gw.config().as_ref().clone(), gw.config_store())
        };

        let mut applied: Vec<String> = Vec::new();

        // ---- scheduler.local_first ----
        if let Some(v) = patch
            .get("scheduler")
            .and_then(|s| s.get("local_first"))
            .and_then(|v| v.as_bool())
        {
            cfg.scheduler.local_first = v;
            applied.push("scheduler.local_first".into());
        }
        if let Some(v) = patch
            .get("scheduler")
            .and_then(|s| s.get("max_price_per_hour"))
            .and_then(|v| v.as_f64())
        {
            cfg.scheduler.max_price_per_hour = Some(v);
            applied.push("scheduler.max_price_per_hour".into());
        }

        // ---- local.* ----
        if let Some(l) = patch.get("local") {
            if let Some(v) = l.get("default_context").and_then(|v| v.as_u64()) {
                cfg.local.default_context = v as u32;
                applied.push("local.default_context".into());
            }
            if let Some(v) = l.get("kv_cache").and_then(|v| v.as_str()) {
                match v {
                    "f16" => cfg.local.kv_cache = mangosteen_core::estimate::KvCacheType::F16,
                    "q8_0" => cfg.local.kv_cache = mangosteen_core::estimate::KvCacheType::Q8_0,
                    "q4_0" => cfg.local.kv_cache = mangosteen_core::estimate::KvCacheType::Q4_0,
                    other => {
                        return Response::json(
                            400,
                            &ErrorResponse::bad_request(
                                format!("未知 kv_cache `{other}`，可选 f16 / q8_0 / q4_0"),
                                Some("local.kv_cache"),
                            ),
                        )
                    }
                }
                applied.push("local.kv_cache".into());
            }
            if let Some(v) = l.get("batch_size").and_then(|v| v.as_u64()) {
                cfg.local.batch_size = v as u32;
                applied.push("local.batch_size".into());
            }
            if let Some(v) = l.get("allow_cpu_fallback").and_then(|v| v.as_bool()) {
                cfg.local.allow_cpu_fallback = v;
                applied.push("local.allow_cpu_fallback".into());
            }
            if let Some(v) = l.get("allow_partial_offload").and_then(|v| v.as_bool()) {
                cfg.local.allow_partial_offload = v;
                applied.push("local.allow_partial_offload".into());
            }
            // 推理引擎切换
            if let Some(v) = l.get("engine").and_then(|v| v.as_str()) {
                match mangosteen_core::config::InferenceEngine::parse(v) {
                    // 军规二：以引擎静态注册表为唯一真相源，未注册插件的引擎
                    // 一律拒绝写入配置，避免用户选到「设置成功但部署必然失败」
                    // 的死路。core 的 is_supported 只是声明，不代表插件存在。
                    Some(e) if mangosteen_engine::plugin_for_name(e.id()).is_some() => {
                        cfg.local.engine = e;
                        applied.push("local.engine".into());
                    }
                    Some(e) => {
                        let available = mangosteen_core::config::InferenceEngine::all()
                            .iter()
                            .filter(|candidate| {
                                mangosteen_engine::plugin_for_name(candidate.id()).is_some()
                            })
                            .map(|candidate| candidate.id())
                            .collect::<Vec<_>>()
                            .join(" / ");
                        return Response::json(
                            400,
                            &ErrorResponse::bad_request(
                                format!(
                                    "推理引擎 `{}` 已声明但插件未注册（未适配），无法选用。当前可用：{available}",
                                    e.display_name()
                                ),
                                Some("local.engine"),
                            ),
                        );
                    }
                    None => {
                        return Response::json(
                            400,
                            &ErrorResponse::bad_request(
                                format!(
                                    "未知推理引擎 `{v}`，可选 {}",
                                    mangosteen_core::config::InferenceEngine::all()
                                        .iter()
                                        .map(|e| e.id())
                                        .collect::<Vec<_>>()
                                        .join(" / ")
                                ),
                                Some("local.engine"),
                            ),
                        )
                    }
                }
            }
        }

        // ---- storage.default_source ----
        if let Some(v) = patch
            .get("storage")
            .and_then(|s| s.get("default_source"))
            .and_then(|v| v.as_str())
        {
            cfg.storage.default_source = v.to_string();
            applied.push("storage.default_source".into());
        }

        // ---- providers.<name>.enabled / options / secret_value ----
        //
        // options 合并写入（驱动专属参数，如优云的 public_key/region）；
        // secret_value 是私钥明文入口：写入 secrets 目录（0700/0600）后
        // 把 SecretRef 指到该文件，配置文件里**绝不落明文**，也不回显。
        if let Some(ps) = patch.get("providers").and_then(|v| v.as_object()) {
            for (name, p) in ps {
                let Some(slot) = cfg.providers.get_mut(name) else {
                    continue;
                };
                if let Some(enabled) = p.get("enabled").and_then(|v| v.as_bool()) {
                    slot.enabled = enabled;
                    applied.push(format!("providers.{name}.enabled"));
                }
                if let Some(opts) = p.get("options").and_then(|v| v.as_object()) {
                    for (k, v) in opts {
                        if let Some(s) = v.as_str() {
                            slot.options.insert(k.clone(), s.to_string());
                            applied.push(format!("providers.{name}.options.{k}"));
                        }
                    }
                }
                if let Some(secret) = p.get("secret_value").and_then(|v| v.as_str()) {
                    let secret = secret.trim();
                    if !secret.is_empty() {
                        match write_provider_secret(name, secret) {
                            Ok(path) => {
                                slot.secret = mangosteen_core::config::SecretRef::File(path);
                                applied.push(format!("providers.{name}.secret"));
                                // 密钥写入成功 → 自动启用该厂商：
                                // 「输入了完整密钥即视为要用这个厂商」，
                                // 用户不必再手动开 enabled 开关。
                                if !slot.enabled {
                                    slot.enabled = true;
                                    applied.push(format!("providers.{name}.enabled"));
                                }
                            }
                            Err(e) => return Response::error(&e),
                        }
                    }
                }
            }
        }

        if applied.is_empty() {
            return Response::json(
                400,
                &ErrorResponse::bad_request(
                    "没有任何可识别的字段被修改。支持的字段见 GET /api/settings",
                    None,
                ),
            );
        }

        // 校验后才落盘：非法配置绝不能写进文件，否则用户下次启动直接失败
        if let Err(e) = cfg.validate() {
            return Response::error(&e);
        }
        match store.save(&cfg) {
            Ok(path) => {
                // 同步更新内存中的配置：否则用户改完设置要重启才生效
                self.gateway.replace_config(cfg);
                // 厂商密钥/参数有变更时热重建云端驱动注册表（不动隧道，
                // 不影响活跃部署）；未生效时给出原因供 UI 提示。
                let providers_reload = if applied.iter().any(|a| a.starts_with("providers.")) {
                    {
                        let (hot, skipped) = self.gateway.reload_cloud_drivers();
                        Some(serde_json::json!({
                            "hot_reload": hot,
                            "skipped": skipped,
                        }))
                    }
                } else {
                    None
                };
                let mut body = serde_json::json!({
                    "ok": true,
                    "path": path.display().to_string(),
                    "applied": applied,
                });
                if let Some(r) = providers_reload {
                    body["providers_reload"] = r;
                }
                Response::json(200, &body)
            }
            Err(e) => Response::error(&e),
        }
    }
}

/// 把厂商私钥写入用户 secrets 目录（0700 目录 / 0600 文件），返回路径。
///
/// 为什么不写 Inline 到 config.toml：配置文件会被备份/复制/进仓库，
/// 明文密钥一旦扩散无法收回；secrets 目录按基线独立存放（0700）。
fn write_provider_secret(
    provider: &str,
    secret: &str,
) -> mangosteen_core::MnResult<std::path::PathBuf> {
    let env = &mangosteen_platform::paths::real_env as &dyn Fn(&str) -> Option<String>;
    let dir = mangosteen_platform::paths::config_dir(env).join("secrets");
    mangosteen_platform::fs::ensure_private_dir(&dir)?;
    let path = dir.join(format!("{provider}_private_key"));
    mangosteen_platform::fs::write_private_file(&path, secret)?;
    Ok(path)
}
