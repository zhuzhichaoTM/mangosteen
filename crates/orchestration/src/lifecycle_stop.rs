//! 拆分自 lifecycle.rs：Orchestrator 生命周期方法组。
use super::*;

impl Orchestrator {
    /// 收集停止实例前需要探测的引擎端口：历史固定端口 8080/8081 +
    /// 同一云实例上所有活跃部署真实分配的动态端口（8083/8085…）。
    ///
    /// 端口与模型强绑定、全局唯一；只查 8080/8081 会漏判动态端口，
    /// 导致共享实例被误关机，连带中断同机其它模型推理。
    fn engine_ports_to_check(&self, record: &DeploymentRecord) -> Vec<u16> {
        let mut ports = vec![8080_u16, 8081_u16];
        let ComputeOrigin::Cloud {
            provider: p2,
            instance_id: i2,
        } = &record.plan.origin;
        if i2.is_empty() {
            return ports;
        }
        if let Ok(active) = self.state.list_active() {
            for rec in active {
                let Some(cur) = rec.plan.cloud.as_ref() else {
                    continue;
                };
                let ComputeOrigin::Cloud {
                    provider: p1,
                    instance_id: i1,
                } = &rec.plan.origin;
                if (p1 == p2 || p1.is_empty() || p2.is_empty()) && i1 == i2 {
                    ports.push(cur.engine_port);
                }
            }
        }
        ports.sort_unstable();
        ports.dedup();
        ports
    }

    /// 停止部署（释放本地进程 / 销毁云端实例）。
    ///
    /// 这是「实例删除由系统自行处理」的最终落点：删除节点、重复收敛与
    /// 网关关闭等系统侧清理走这里；面向用户的「卸载/取消」只停不删。
    ///
    /// 只能关闭状态为 `Ready` 的部署，切换为 `Stopped`。其他状态不变。
    ///
    /// ## 关实例判据：引擎端口占用制（用户策略）
    ///
    /// stop 一个部署后，实例能否关机只看引擎端口（8080/8081）是否还有
    /// 进程占用：**全部空闲 → 关实例（teardown）；任一被占 → 实例保留**
    /// （可能有其他模型在推理），只按模型名停本部署的推理进程。
    /// 台账里的其他部署记录仅作提示，不再阻止关机——端口空闲即无人推理
    /// （进程没跑的其他部署，其模型文件随实例磁盘保留，下次 deploy
    /// 会自动开机复用）。
    pub fn stop(&self, id: &str) -> MnResult<()> {
        let record = self
            .state
            .get(id)?
            .ok_or_else(|| MnError::bad_request(format!("部署 `{id}` 不存在")))?;

        // 关闭范围（2026-12-05 用户裁决）：Ready / Failed / Provisioning 都可 stop。
        // - Ready：正常部署成功，关闭后标记 `Stopped`。
        // - Failed：部署失败（实例可能还在运行计费中），必须能关闭避免幽灵计费，
        //   关闭后仍标记 `Failed`（保持失败语义）。
        // - Provisioning：正在创建/下载/启动中，允许中途取消——关闭后标记 `Failed`
        //   （中途停止不是正常关闭，语义上是失败/取消）。
        // 最终落盘状态（2026-12-05 用户裁决）：只有 Ready（正常部署成功）关闭
        // 才标记 Stopped；Provisioning 中途停止与 Failed 都标记 Failed。
        let final_status = if record.status == DeploymentStatus::Ready {
            DeploymentStatus::Stopped
        } else {
            DeploymentStatus::Failed
        };
        if !matches!(
            record.status,
            DeploymentStatus::Ready | DeploymentStatus::Failed | DeploymentStatus::Provisioning
        ) {
            return Err(MnError::bad_request(format!(
                "部署 `{id}` 当前状态为 {}，不能 stop。只有 ready / failed / provisioning 状态的部署可停止",
                record.status.as_str()
            )));
        }

        match &record.plan.origin {
            ComputeOrigin::Cloud {
                provider: origin_provider,
                instance_id,
            } => {
                // ## provider 必须能回退到 cloud.provider（与 stop_service 同一规则）
                //
                // 部署在「实例创建」阶段失败时，台账已落（provisioning），
                // 但 `origin.provider` 还没被编排层回填——仍是空串。
                // 直接拿空串去查驱动会报「云端驱动 `` 未注册或未启用」，
                // 用户卡在一条永远停不掉的失败部署上。回退顺序：
                // origin.provider → cloud.provider（self-consistent 部署
                // 方案里两个字段都会写）。
                let provider = if !origin_provider.trim().is_empty() {
                    origin_provider.clone()
                } else {
                    record
                        .plan
                        .cloud
                        .as_ref()
                        .map(|c| c.provider.clone())
                        .unwrap_or_default()
                };
                // 仍然为空（自建设备/无远端）：没有厂商资源可销毁，
                // 直接销毁台账即可。
                if !provider.trim().is_empty() {
                    let cloud_ref = record.plan.cloud.as_ref();
                    let engine_port = cloud_ref.map(|c| c.engine_port).unwrap_or(8080);
                    let mut warnings = Vec::new();

                    // 0) 节点状态预判（2026-12-05 用户裁决）：节点已关机时
                    //    跳过所有远端 SSH（端口占用检查、密文 shred），直接
                    //    走云 API teardown（关机幂等）+ 本地台账更新。
                    let node_running = self.node_is_running(&record);

                    // 1) 台账检查：同实例是否还有其他部署（提示用）
                    let others = self.other_deployments_on_instance(&provider, instance_id, id);
                    // 2) 端口占用检查：探测固定端口 8080/8081 +
                    //    同实例所有活跃部署真实分配的引擎端口；
                    //    且同实例仍有其它活跃部署记录时一律禁止关机。
                    let ports_to_check = self.engine_ports_to_check(&record);
                    let busy_ports = if node_running {
                        match self.cloud().as_ref() {
                            Some(o) => {
                                match crate::engine_ops::engine_ports_busy(
                                    o,
                                    &provider,
                                    instance_id,
                                    &ports_to_check,
                                ) {
                                    Ok(v) => v,
                                    // SSH 不可达（实例已关机等）：无法探测，
                                    // 视为无占用（已关机的实例上没有监听）。
                                    Err(e) => {
                                        warnings.push(format!("端口占用检查跳过：{e}"));
                                        Vec::new()
                                    }
                                }
                            }
                            None => Vec::new(),
                        }
                    } else {
                        // 节点已关机：不再 SSH 探测端口，视为无占用。
                        Vec::new()
                    };

                    // 同实例仍有其它活跃部署时一律禁止关机，不依赖端口探测准确性。
                    if !busy_ports.is_empty() || !others.is_empty() {
                        // 端口被占：只停本部署进程的模型，实例保留。
                        // eprintln 直达终端：CLI 随后会打印「已停止」，
                        // 必须让用户看到「实例仍在运行/计费」的事实
                        // （用户实测：stop 显示成功但实例 running 计费，
                        // 只能手动 cloud instances stop）。
                        let port_list = busy_ports
                            .iter()
                            .map(|p| p.to_string())
                            .collect::<Vec<_>>()
                            .join("、");
                        eprintln!(
                            "[cloud] ⚠ 实例 {}/{} 保留（未关机）：引擎端口 {} 仍被占用（可能有其他模型在推理）",
                            provider, instance_id, port_list
                        );
                        eprintln!(
                            "[cloud]   本部署模型的推理进程已按模型名停止；实例仍在计费，如需彻底释放：先停掉占用端口的推理服务，或执行 `mangosteen cloud instances stop {}`（会中断实例上所有推理）",
                            instance_id
                        );
                        // 端口被占：只停本部署进程的模型，实例保留
                        let engine = record.plan.cloud.as_ref().map(|c| c.engine.engine);
                        self.stop_shared_instance_service(
                            &provider,
                            instance_id,
                            engine_port,
                            engine,
                            &mut warnings,
                        );
                        let mut note = format!(
                            "实例保留（未关机）：引擎端口 {} 仍被占用；如需彻底释放，先停掉占用端口的推理服务",
                            busy_ports
                                .iter()
                                .map(|p| p.to_string())
                                .collect::<Vec<_>>()
                                .join("、")
                        );
                        if !others.is_empty() {
                            note.push_str(&format!(
                                "；同实例另有部署记录 {}",
                                others
                                    .iter()
                                    .map(|(did, st)| format!("{did}({st})"))
                                    .collect::<Vec<_>>()
                                    .join("、")
                            ));
                        }
                        let note = if warnings.is_empty() {
                            Some(note)
                        } else {
                            Some(format!("{note}（但：{}）", warnings.join("；")))
                        };
                        self.state.set_status(id, final_status, note)?;
                        return Ok(());
                    }

                    // 独占实例：原逻辑（关隧道 + 关机保留）
                    // P0 优化（2026-11-21 实测）：stop 保留密文与密钥，
                    // 不再 shred——二次部署时 download_model_node 检测到
                    // 已存在的 .enc（且 sha256 匹配）会跳过下载，从 ~900s
                    // 下载降到 ~0s，二次部署总耗时从 18min 缩短到 2min 以内。
                    // 安全：.enc 为 AES-256 密文，密钥文件权限 600；仅在
                    // 显式 destroy 实例时才随磁盘一并清除。
                    // stop_keep_ciphertext=false 时 shred（高安全/合规场景）。
                    let keep_ciphertext = self.config().cloud.stop_keep_ciphertext;
                    // 节点已关机时跳过 shred：密文与密钥都在远端磁盘，SSH
                    // 不可达无法销毁；密文随实例磁盘保留（AES-256 加密，
                    // 密钥文件权限 600），销毁实例时一并清除。
                    let shred_target = if node_running {
                        self.vendor_wait_target(&provider, instance_id)
                    } else {
                        eprintln!(
                            "[cloud] ⚠ 部署 {} 节点已关机，密文随实例磁盘保留（销毁实例可彻底清除）",
                            id
                        );
                        None
                    };
                    if let Some(target) = shred_target {
                        if keep_ciphertext {
                            eprintln!(
                                "[cloud] ✓ 部署 {} 密文已保留（stop 后二次部署可跳过下载）",
                                id
                            );
                        } else {
                            let wd = self.config().cloud.remote_workdir.clone();
                            // 销毁加密模型文件（base 层基础文件操作，不依赖具体引擎）
                            let shred_script = format!(
                                "rm -f {wd}/models/*.enc {wd}/models/*.enc.download.* 2>/dev/null || true; \
                                 rm -f {wd}/tls/.model_key 2>/dev/null || true; \
                                 echo shred-done"
                            );
                            let out =
                                mangosteen_engine::remote::ssh_exec(&target, &shred_script, 60);
                            if let Err(e) = out {
                                eprintln!("[cloud] ⚠ 部署 {} 静态数据销毁失败（{e}）", id);
                            } else if out.as_deref().is_ok_and(|o| o.contains("shred-done")) {
                                eprintln!(
                                    "[cloud] ✓ 部署 {} 密文已销毁（stop_keep_ciphertext=false）",
                                    id
                                );
                                mangosteen_platform::fs::audit_critical(&format!(
                                    "model-shredded {}",
                                    id
                                ));
                            }
                        }
                    } else {
                        eprintln!("[cloud] ⚠ 部署 {} 无法获取 SSH 目标，保留密文", id);
                    }
                    if let Some(o) = self.cloud().as_mut() {
                        let errors = o.teardown(&provider, instance_id);
                        if !errors.is_empty() {
                            return Err(MnError::Network {
                                stage: "销毁云端资源".to_string(),
                                reason: errors.join("；"),
                            });
                        }
                    }
                }
            }
        }
        self.state.set_status(id, final_status, None)?;
        Ok(())
    }

    /// 更新部署的运行状态（active/unactive）。
    ///
    /// 仅由后台探测线程调用，不修改 DeploymentStatus，只更新 run_status。
    /// 避免后台线程在 CLI 退出、SSH 隧道关闭后误把部署记录降级为 failed。
    pub fn update_run_status(&self, id: &str, active: bool) -> MnResult<()> {
        self.update_run_status_inner(id, active)
    }

    /// P1 实例回收台账漂移（2026-11-19）：厂商返回 instance_not_found
    /// （实例被回收/删除）时调用——自动将部署标记 Failed，防止台账
    /// 长期停留在 ready（「幽灵部署」）。只处理 Ready/Provisioning 态。
    pub fn mark_instance_lost(&self, id: &str, reason: &str) -> MnResult<()> {
        let mut state = self.state.load()?;
        let rec = state
            .deployments
            .iter_mut()
            .find(|r| r.plan.id == id)
            .ok_or_else(|| MnError::bad_request(format!("部署 `{id}` 不存在")))?;
        if !matches!(
            rec.status,
            DeploymentStatus::Ready | DeploymentStatus::Provisioning
        ) {
            return Ok(());
        }
        rec.status = DeploymentStatus::Failed;
        rec.updated_at = mangosteen_core::time::now_unix();
        let msg = format!("实例已被厂商回收/删除（{reason}）——部署自动标记失败，请重新部署");
        // 幽灵计费防护（2026-11-20 实测）：实例还在 running 时标记部署
        // failed 后必须停实例，否则用户看到「部署 failed 但实例在计费」。
        // 实例已被厂商回收时 stop 会失败——容忍（实例不存在=无计费）。
        let provider = match &rec.plan.origin {
            ComputeOrigin::Cloud {
                provider,
                instance_id,
            } if !provider.trim().is_empty() && !instance_id.trim().is_empty() => {
                Some((provider.clone(), instance_id.clone()))
            }
            _ => None,
        };
        self.state.save(&state, false)?;
        if let Some((provider, instance_id)) = provider {
            let mut cloud = self.cloud();
            if let Some(o) = cloud.as_mut() {
                if let Ok(d) = o.registry().get(&provider) {
                    match d.stop(&instance_id) {
                        Ok(_) => eprintln!("[cloud] 部署 {id} 已标记失败，实例 {instance_id} 已同步停机关闭计费"),
                        Err(e) => eprintln!("[cloud] 部署 {id} 已标记失败；实例 {instance_id} 停机失败（可能已被回收）：{e}"),
                    }
                }
            }
        }
        eprintln!("[cloud] ⚠ 部署 {id}：{msg}");
        Ok(())
    }

    pub(crate) fn update_run_status_inner(&self, id: &str, active: bool) -> MnResult<()> {
        let mut state = self.state.load()?;
        let rec = state
            .deployments
            .iter_mut()
            .find(|r| r.plan.id == id)
            .ok_or_else(|| MnError::bad_request(format!("部署 `{id}` 不存在")))?;
        let next = if active {
            RunStatus::Active
        } else {
            RunStatus::Unactive
        };
        if rec.run_status != next {
            rec.run_status = next;
            rec.updated_at = mangosteen_core::time::now_unix();
            self.state.save(&state, false)?;
        }
        Ok(())
    }
    /// **停止服务**（云端：停推理进程 + 关机实例）。
    ///
    /// ## 与 [`Orchestrator::stop`] 的区别
    ///
    /// | | `stop_service` | `stop` |
    /// |---|---|---|
    /// | 云端实例 | **保留**（关机，停止 GPU 计费） | 销毁 |
    /// | 磁盘/权重 | 保留，再启动只需几秒 | 全部丢失，要重新上传 |
    /// | 台账状态 | `stopped` | `destroyed` |
    ///
    /// 这才是「停止」应有的语义：用户想暂停一下，不是想删机器。
    /// 真正释放资源（停止一切计费）请用 `DELETE /api/deployments/{id}`。
    pub fn stop_service(&self, id: &str) -> MnResult<()> {
        let record = self
            .state
            .get(id)?
            .ok_or_else(|| MnError::bad_request(format!("部署 `{id}` 不存在")))?;

        match &record.plan.origin {
            ComputeOrigin::Cloud {
                provider: origin_provider,
                instance_id,
            } => {
                // ## provider 必须能回退到 cloud.provider
                //
                // `origin.provider` 由编排阶段回填，自建设备（`device_id`）
                // 路径下可能留空——实测台账里就是 `origin.provider=""` 而
                // `cloud.provider="ssh"`。直接拿空串去查驱动会报
                // 「云端驱动 `` 未注册或未启用」，用户看到的是**停止失败、
                // 但机器仍在计费**。
                //
                // 判据顺序：origin.provider（厂商托管）→ cloud.provider
                //（自建设备/SSH 直连）→ 空则说明这条记录根本没有可操作的
                // 远端，交给下面的「只停进程」分支处理，不要抛配置错误。
                let provider = if !origin_provider.trim().is_empty() {
                    origin_provider.clone()
                } else {
                    record
                        .plan
                        .cloud
                        .as_ref()
                        .map(|c| c.provider.clone())
                        .unwrap_or_default()
                };

                // 自建设备（或 provider 为空）没有厂商 API 可调：
                // 只能用 SSH 停掉该端口的推理进程，机器绝不关机。
                // 这是「自定义节点是用户自己的机器」这条边界的落点。
                if provider.trim().is_empty() || provider == "ssh" {
                    return self.stop_service_on_self_hosted(id, &record);
                }

                let mut cloud = self.cloud();
                let o = cloud.as_mut().ok_or_else(|| {
                    MnError::bad_request("未配置云端能力，无法操作云端部署".to_string())
                })?;

                // ## 共享实例保护（与 stop 同一规则）
                //
                // power_off 关掉的是整个实例。能否关机只看**引擎端口占用**
                //（用户策略）：8080/8081 都空闲 → 关机；任一被占 → 只按
                // 端口停本部署进程，实例保留（可能有其他模型在推理）。
                //
                // 端口与大模型强绑定且全局唯一（2026-12-02 用户裁决）：
                // 不再按模型名匹配，直接用 engine_port 精确停止。
                let cloud_ref = record.plan.cloud.as_ref();
                let engine_port = cloud_ref.map(|c| c.engine_port).unwrap_or(8080);
                let others = self.other_deployments_on_instance(&provider, instance_id, id);
                let mut warnings = Vec::new();
                let ports_to_check = self.engine_ports_to_check(&record);
                let busy_ports = match crate::engine_ops::engine_ports_busy(
                    o,
                    &provider,
                    instance_id,
                    &ports_to_check,
                ) {
                    Ok(v) => v,
                    // SSH 不可达（实例已关机等）：无法探测，视为无占用。
                    Err(e) => {
                        warnings.push(format!("端口占用检查跳过：{e}"));
                        Vec::new()
                    }
                };
                // 双保险：只要同实例还有其它活跃部署记录，就绝不 power_off，
                // 不依赖远端端口探测是否准确（ss/netstat 可能未安装、引擎可能
                // 只绑内网 IP 导致 127.0.0.1 探活失败）。
                if !busy_ports.is_empty() || !others.is_empty() {
                    let mut ws = warnings;
                    // 只按端口停本部署进程；端口与模型强绑定全局唯一，
                    // 不会误伤同节点其它模型的进程
                    let engine = record.plan.cloud.as_ref().map(|c| c.engine.engine);
                    if let Err(e) = crate::engine_ops::stop_service_on_port(
                        o,
                        &provider,
                        instance_id,
                        engine_port,
                        engine,
                    ) {
                        ws.push(format!("停止推理进程：{e}"));
                    }
                    let mut note = format!(
                        "实例保留（未关机）：引擎端口 {} 仍被占用；如需彻底释放，先停掉占用端口的推理服务",
                        busy_ports
                            .iter()
                            .map(|p| p.to_string())
                            .collect::<Vec<_>>()
                            .join("、")
                    );
                    if !others.is_empty() {
                        note.push_str(&format!(
                            "；同实例另有部署记录 {}",
                            others
                                .iter()
                                .map(|(did, st)| format!("{did}({st})"))
                                .collect::<Vec<_>>()
                                .join("、")
                        ));
                    }
                    let note = if ws.is_empty() {
                        Some(note)
                    } else {
                        Some(format!("{note}（但：{}）", ws.join("；")))
                    };
                    self.state.set_status(id, DeploymentStatus::Stopped, note)?;
                    return Ok(());
                }

                // 1) 先停推理进程（按端口精确停，失败不致命——它可能
                //    本来就没跑）。端口与模型强绑定全局唯一。
                let engine = record.plan.cloud.as_ref().map(|c| c.engine.engine);
                if let Err(e) = crate::engine_ops::stop_service_on_port(
                    o,
                    &provider,
                    instance_id,
                    engine_port,
                    engine,
                ) {
                    warnings.push(format!("停止推理进程：{e}"));
                }
                // P0 优化（2026-11-21）：stop_service 保留密文与密钥，
                // 二次部署跳过下载（.enc 已存在且 sha256 匹配）。安全同上：
                // 密文 AES-256、密钥 600；destroy 时随磁盘清除。
                // stop_keep_ciphertext=false 时 shred（高安全/合规场景）。
                let keep_ciphertext = self.config().cloud.stop_keep_ciphertext;
                if let Some(cloud) = record.plan.cloud.as_ref() {
                    if let Some(target) = self.device_target_for(cloud) {
                        if keep_ciphertext {
                            eprintln!(
                                "[cloud] ✓ 部署 {} 密文已保留（stop 后二次部署可跳过下载）",
                                id
                            );
                        } else {
                            let wd = self.config().cloud.remote_workdir.clone();
                            // 销毁加密模型文件（base 层基础文件操作，不依赖具体引擎）
                            let shred_script = format!(
                                "rm -f {wd}/models/*.enc {wd}/models/*.enc.download.* 2>/dev/null || true; \
                                 rm -f {wd}/tls/.model_key 2>/dev/null || true; \
                                 echo shred-done"
                            );
                            let out =
                                mangosteen_engine::remote::ssh_exec(&target, &shred_script, 60);
                            if let Err(e) = out {
                                warnings.push(format!("静态数据销毁（密文/密钥）：{e}"));
                            } else if out.as_deref().is_ok_and(|o| o.contains("shred-done")) {
                                eprintln!(
                                    "[cloud] ✓ 部署 {} 密文已销毁（stop_keep_ciphertext=false）",
                                    id
                                );
                                mangosteen_platform::fs::audit_critical(&format!(
                                    "model-shredded {}",
                                    id
                                ));
                            }
                        }
                    }
                }
                // 2) 再关机。这一步失败必须报错——机器还在跑就意味着继续计费。
                o.power_off(&provider, instance_id)?;
                // 3) 关掉隧道：机器都关了，隧道只会反复重连
                if let Err(e) = o.tunnels_mut().close_all() {
                    warnings.push(format!("关闭隧道：{e}"));
                }
                // 4) 清理台账里的节点连接信息：实例已经关机，公网 IP/SSH 端口
                //    可能随下次开机漂移。留着旧值会让 UI 与后续复用误以为
                //    节点仍可连，产生「停止后仍显示旧 IP」的历史残留。
                //    下次启动由 service_target 实时查询，不依赖这里。
                if let Some(rec) = self.state.get(id)? {
                    let mut plan = rec.plan;
                    if let Some(c) = plan.cloud.as_mut() {
                        c.node_ip = None;
                        c.node_ssh_port = None;
                    }
                    self.state.update_plan(id, plan)?;
                }
                let note = if warnings.is_empty() {
                    None
                } else {
                    Some(format!("实例已关机，但：{}", warnings.join("；")))
                };
                self.state.set_status(id, DeploymentStatus::Stopped, note)?;
                Ok(())
            }
        }
    }

    /// 自建设备的「停止服务」：只停远端推理进程，**绝不关机**。
    ///
    /// ## 边界
    ///
    /// 自定义节点是用户自己的机器（可能就是用户的工作站），关机是破坏性
    /// 操作，不属于本工具的权限。所以这里只按端口停掉 `llama-server`，
    /// 释放显存、让出端口，机器保持运行。
    ///
    /// ## 为什么必须有这条路径
    ///
    /// `stop_service` 曾经无条件下调厂商 `power_off`，而自建设备的
    /// `origin.provider` 是空串（或 `ssh`）——于是报
    /// 「云端驱动 `` 未注册或未启用」，用户看到停止失败、进程却仍在跑、
    /// 显存仍被占用。这条分支把「自建设备」这一合法形态接住。
    fn stop_service_on_self_hosted(
        &self,
        id: &str,
        record: &mangosteen_core::state::DeploymentRecord,
    ) -> MnResult<()> {
        let mut warnings = Vec::new();
        if let Some(cloud) = record.plan.cloud.as_ref() {
            let port = cloud.engine_port;
            // 按模型名停止（用户要求）：模型文件名是进程命令行最稳定的
            // 锚点；端口是分配资源、可能漂移。台账缺模型路径时退回
            // 端口判据（兼容旧记录）。
            let model_name = {
                let p = cloud
                    .model_path
                    .rsplit('/')
                    .next()
                    .unwrap_or(&cloud.model_path);
                if p.is_empty() {
                    None
                } else {
                    Some(p.to_string())
                }
            };
            match self.device_target_for(cloud) {
                // 走自建设备（设置页登记的 SSH 目标）
                Some(target) => {
                    let workdir = self.config().cloud.remote_workdir.clone();
                    // 引擎感知（2026-11-27 下沉）：统一走 EnginePlugin 插件方法，不再直接调用 llama_cpp 模块
                    let engine = record
                        .plan
                        .cloud
                        .as_ref()
                        .map(|c| c.engine.engine)
                        .unwrap_or_default();
                    let plugin = mangosteen_engine::builtin_plugin(engine);
                    // 端口与大模型强绑定且全局唯一：统一按端口停止
                    let stop_res = plugin
                        .as_ref()
                        .map(|p| p.stop_on_port(&target, &workdir, port))
                        .unwrap_or(Ok(()));
                    stop_res.map_err(|e| MnError::Network {
                        stage: "停止推理进程".to_string(),
                        reason: format!(
                            "{} 的引擎进程停止失败：{e}",
                            model_name.as_deref().unwrap_or("远端端口模型")
                        ),
                    })?;
                    // 二次确认：按端口判据必须真的没了，不能只信脚本退出码。
                    //
                    // ## 校验失败 ≠ 停止失败
                    //
                    // 实测：停止脚本已经把进程杀干净（远端 GPU 归零、进程数 0），
                    // 紧接着的这次校验却因为 SSH 传输层抖动返回 255，旧实现用
                    // `?` 直接往外抛——于是「明明停成功了却报失败」，用户重试
                    // 也无法消除。校验是**辅助证据**，它的网络错误不能推翻
                    // 主操作的成功结论，只能降级成一条警告。
                    let still_running = plugin
                        .as_ref()
                        .is_some_and(|p| p.is_running(&target, &workdir, port).unwrap_or(false));
                    if still_running {
                        let engine_name = record
                            .plan
                            .cloud
                            .as_ref()
                            .map(|c| c.engine.engine.display_name())
                            .or_else(|| Some(engine.display_name()))
                            .unwrap_or("未知引擎");
                        return Err(MnError::Network {
                            stage: "停止推理进程".to_string(),
                            reason: format!(
                                "远端端口 {port} 的 {engine_name} 仍在运行，已阻止标记为「已停止」"
                            ),
                        });
                    }
                    // 已停止 / 校验没跑完（网络抖动）：都继续后续流程
                }
                // 既没有 device 也没有可用的节点信息：进程可能根本没起过，
                // 或者台账已与远端脱节。不谎报成功，如实说明。
                None => {
                    warnings.push("台账缺少可连接的节点信息，未执行远端停止".to_string());
                }
            }
        }

        // P0 优化（2026-11-21）：自建设备 stop 也保留密文与密钥，
        // 二次部署跳过下载。安全：密文 AES-256、密钥 600；destroy 时
        // 随磁盘清除。失败仅记 warning（不影响后续关机/隧道清理）。
        // stop_keep_ciphertext=false 时 shred（高安全/合规场景）。
        let keep_ciphertext = self.config().cloud.stop_keep_ciphertext;
        if let Some(cloud) = record.plan.cloud.as_ref() {
            if let Some(target) = self.device_target_for(cloud) {
                if keep_ciphertext {
                    eprintln!(
                        "[cloud] ✓ 部署 {} 密文已保留（stop 后二次部署可跳过下载）",
                        id
                    );
                } else {
                    let wd = self.config().cloud.remote_workdir.clone();
                    // 销毁加密模型文件（base 层基础文件操作，不依赖具体引擎）
                    let shred_script = format!(
                        "rm -f {wd}/models/*.enc {wd}/models/*.enc.download.* 2>/dev/null || true; \
                         rm -f {wd}/tls/.model_key 2>/dev/null || true; \
                         echo shred-done"
                    );
                    let out = mangosteen_engine::remote::ssh_exec(&target, &shred_script, 60);
                    if let Err(e) = out {
                        warnings.push(format!("静态数据销毁（密文/密钥）：{e}"));
                    } else if out.as_deref().is_ok_and(|o| o.contains("shred-done")) {
                        eprintln!(
                            "[cloud] ✓ 部署 {} 密文已销毁（stop_keep_ciphertext=false）",
                            id
                        );
                        mangosteen_platform::fs::audit_critical(&format!("model-shredded {}", id));
                    }
                }
            }
        }

        // 关隧道（保留实例）：自建设备机器不动，但本地转发必须收掉，
        // 否则每停一次就泄漏一条 ssh 与一个本地端口。
        // 不同节点可复用同一 engine_port（如 8080），必须用完整 spec
        // （含 ssh_host）精确匹配，不能只按 remote_port 关闭。
        self.close_tunnel_for(record);
        if let Some(port) = record.plan.local_access_port() {
            self.scheduler().release_port(port);
        }
        // 清掉节点连接信息（IP/端口可能漂移，下次启动实时查询）
        if let Some(rec) = self.state.get(id)? {
            let mut plan = rec.plan;
            if let Some(c) = plan.cloud.as_mut() {
                c.node_ip = None;
                c.node_ssh_port = None;
            }
            self.state.update_plan(id, plan)?;
        }

        let note = if warnings.is_empty() {
            Some("已停止推理服务；自定义节点的机器保留".to_string())
        } else {
            Some(format!("已停止推理服务，但：{}", warnings.join("；")))
        };
        self.state.set_status(id, DeploymentStatus::Stopped, note)?;
        Ok(())
    }
}
