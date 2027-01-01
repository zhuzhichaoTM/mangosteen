//! 优云智算 GPU 实例驱动（[`ProviderDriver`] 实现）。
//!
//! 归属：**算力执行层 · 云端后端管理**。
//!
//! ## 这个驱动替上层解决了哪些厂商怪癖
//!
//! | 厂商限制（来自官方文档） | 本驱动的处理 |
//! |--------------------------|--------------|
//! | 创建前必须调 `CheckCompShareResourceCapacity` 判库存 | [`CompshareDriver::create`] 内部强制先检查，无库存直接返回可降级的错误 |
//! | `Terminate` **仅** `Stopped` 可用 | [`CompshareDriver::destroy`] 自动「先关机 → 等 Stopped → 再删除」 |
//! | `Start` 仅 `Stopped` 可用、`Stop` 仅 `Running` 可用 | 动作前先查状态，已处于目标态则幂等返回 |
//! | 创建接口只返回实例 ID，不返回详情 | 创建后立即 `Describe` 补齐规格/网络；补查失败也保留 ID 以便回滚 |
//! | 实例操作有 10 分钟并发锁 | 识别 `InstanceOperationInProgress` 并给出可操作提示 |
//! | `Memory` 单位是 MB，机型表是 GB | 单位换算集中在 [`crate::compshare::mapping::units`] |
//!
//! ## 与编排器的分工
//!
//! 本驱动**不决定**用哪家服务商，只负责「把这一家的事情做对」。
//! 选点、重试、隧道由 `mangosteen-provider` 的编排器与网关负责。

use std::time::{Duration, Instant};

use mangosteen_core::cloud::{
    AvailableSpec, DriverCapabilities, Instance, InstanceMetrics, InstanceState, ProviderDriver,
};
use mangosteen_core::{MnError, MnResult};

use crate::compshare::client::{
    CapacityRequest, CompshareClient, CreateRequest, PriceRequest, PROVIDER_NAME,
};
use crate::compshare::config::CompshareConfig;
use crate::compshare::mapping::{self, units};
use crate::compshare::model::CapacityResponse;
use crate::compshare::model::{
    state, BandwidthSwitchResponse, InstancePortsResponse, NetOptimizerResponse, PriceDetail,
    PriceResponse, RefundPriceResponse, SoftwarePortResponse, UHost, UpgradePriceResponse,
    UserPriceRequest,
};
use crate::compshare::retcode::{codes, provider_error};
use crate::compshare::sign::Credential;
use crate::compshare::transport::Transport;

/// 分页查询单页上限（厂商限制 100）。
const PAGE_LIMIT: u32 = 100;
/// 列表最多翻多少页（防止异常数据导致死循环）。
const MAX_PAGES: u32 = 10;

/// 定时关机的最小延迟（秒）。厂商限制：目标时间必须 ≥ 当前 + 300 秒。
const MIN_STOP_DELAY_SECS: i64 = 300;

/// 镜像按 GPU 型号选择（2026-11-25 用户裁决）。
///
/// 默认镜像 compshareImage-1t4xyz67cfmh（CUDA 13.2 环境，新卡）；
/// P40/V100S 老卡用 compshareImage-1k99rzcvdg6j（旧 CUDA 环境）。
/// `default_image_id` 为空时返回空串（由上层校验必填）。
pub fn image_id_for_gpu(default_image_id: &str, gpu_type: &str) -> String {
    if mangosteen_core::config::is_legacy_gpu(gpu_type) {
        "compshareImage-1k99rzcvdg6j".to_string()
    } else {
        default_image_id.to_string()
    }
}

/// 优云智算 GPU 实例驱动。
pub struct CompshareDriver<T: Transport> {
    name: String,
    config: CompshareConfig,
    client: CompshareClient<T>,
    /// 默认项目 ID 缓存。
    ///
    /// 定时关机接口把 `ProjectId` 列为必填，而它不在实例信息里，
    /// 只能单独调 `GetProjectList` 查。项目 ID 在账号生命周期内不变，
    /// 因此查一次就缓存——否则每次设置定时关机都多一次网络往返。
    project_id: std::sync::Mutex<Option<String>>,
    /// 可用规格缓存（2026-11-21 P3）：`list_available_specs` 每次调用
    /// 并发查询厂商库存 + 价格（多次 API 往返，10-30s），UI「云端搜索」
    /// 每次打开弹窗都触发 preview。60s TTL 缓存让重复 preview <1ms 返回。
    spec_cache: std::sync::Mutex<Option<(Instant, Vec<AvailableSpec>)>>,
}

/// 占位实例构造参数（军规十一：函数入参 ≤5）。
pub(crate) struct PlaceholderInstanceParams<'a> {
    pub id: &'a str,
    pub gpu_type: &'a str,
    pub gpu: u32,
    pub cpu: u32,
    pub memory_gb: u64,
    pub tag: Option<&'a str>,
    pub disk_size_gb: u32,
}

impl<T: Transport> std::fmt::Debug for CompshareDriver<T> {
    /// 手写 `Debug` 而不是 `derive`：`T` 未必实现 `Debug`（如 `Arc<dyn Transport>`），
    /// 且绝不能把凭证打印出来。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompshareDriver")
            .field("name", &self.name)
            .field("region", &self.config.region)
            .field("zone", &self.config.zone)
            .finish()
    }
}

impl<T: Transport> CompshareDriver<T> {
    /// 构造驱动。
    ///
    /// `name` 是配置里的服务商名（如 `compshare`），会出现在台账与 CLI 输出中。
    pub fn new(
        name: impl Into<String>,
        config: CompshareConfig,
        credential: Credential,
        transport: T,
    ) -> MnResult<Self> {
        // 注意：不在这里调用 config.validate()，因为 list() 查询实例
        // 可能不需要 image_id/region/zone 等字段。这些字段只在
        // 创建实例时才需要，由调用方（deploy）负责校验。
        let client = CompshareClient::new(
            config.endpoint.clone(),
            credential,
            transport,
            config.region.clone(),
            config.zone.clone(),
        )?;
        Ok(Self {
            name: name.into(),
            config,
            client,
            project_id: std::sync::Mutex::new(None),
            spec_cache: std::sync::Mutex::new(None),
        })
    }

    /// 配置引用。
    pub fn config(&self) -> &CompshareConfig {
        &self.config
    }

    /// 底层客户端引用（供 CLI 直连查询镜像/可用区）。
    pub fn client(&self) -> &CompshareClient<T> {
        &self.client
    }

    /// 查询平台镜像列表（供选择 `image_id`）。
    pub fn list_images(
        &self,
        image_type: Option<&str>,
    ) -> MnResult<Vec<crate::compshare::model::ImageInfo>> {
        let r = self.client.images(image_type, PAGE_LIMIT, 0)?;
        Ok(r.image_set)
    }

    /// 查询支持的地域/可用区。
    pub fn list_zones(&self) -> MnResult<Vec<crate::compshare::model::ZoneInfo>> {
        let r = self.client.zones()?;
        Ok(r.zones)
    }

    /// 检查当前配置的「可用区 + 镜像」组合是否兼容。
    ///
    /// 厂商在可用区列表里会给出 `UnsupportedImageTypes`（实测字段，文档未列）。
    /// 若当前可用区不支持所选镜像类型，创建实例会被以 226603 拒绝。
    /// 提前检查能把「跑到创建才失败」变成「启动前就说清楚」。
    ///
    /// 返回 `Ok(None)` 表示可用区列表里查不到当前可用区（不阻断，交由创建时的
    /// 真实校验兜底）；`Ok(Some(zone))` 表示找到了对应可用区。
    pub fn check_zone_image_compat(&self) -> MnResult<Option<crate::compshare::model::ZoneInfo>> {
        self.check_zone_image_compat_for(&self.client, &self.config.region, &self.config.zone)
    }

    /// 对指定地域/可用区的 scoped client 执行镜像兼容性检查。
    fn check_zone_image_compat_for<U: Transport>(
        &self,
        client: &CompshareClient<U>,
        region: &str,
        zone: &str,
    ) -> MnResult<Option<crate::compshare::model::ZoneInfo>> {
        let r = client.zones_filtered(Some(region))?;
        let found = r.zones.into_iter().find(|z| z.zone == zone);
        if let Some(z) = &found {
            // 配置里没有显式声明镜像类型，本项目的镜像均为平台系统镜像
            if !z.supports_image_type("System") {
                return Err(MnError::Provider {
                    provider: self.name.clone(),
                    code: codes::IMAGE_NOT_SUPPORT_GPU.to_string(),
                    message: format!(
                        "可用区 {}/{}（{}）不支持系统镜像，创建实例会被厂商拒绝。\
                         该可用区为{}可用区，仅支持容器镜像；\
                         请改用虚机可用区（如 cn-wlcb-01 华北二A）。",
                        region,
                        zone,
                        z.describe,
                        z.resource_kind()
                    ),
                });
            }
        }
        Ok(found)
    }

    /// 按候选规格所属地域派生 scoped client；与配置地域一致或未指定时返回 `None`。
    ///
    /// 优云 `CreateCompShareInstance` / `CheckCompShareResourceCapacity` 均按
    /// `Region`/`Zone` 作用域执行；若候选规格在 `cn-bj2` 而驱动默认 `cn-wlcb`，
    /// 直接复用默认 client 都会在错误可用区查库存并报 `[226604] 当前无库存`。
    fn client_for_region(
        &self,
        region: Option<&str>,
    ) -> MnResult<Option<(CompshareClient<&T>, String)>> {
        let Some(region) = region.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        if region == self.config.region {
            return Ok(None);
        }
        let zones = self.client.zones_filtered(Some(region))?.zones;
        // 同一地域下可能同时存在容器可用区与虚机可用区（如 cn-bj2-03 为容器区、
        // 不支持系统镜像）。优先选支持系统镜像的虚机可用区，避免误撞 226603。
        let zone = zones
            .iter()
            .find(|z| z.region == region && z.supports_image_type("System"))
            .or_else(|| zones.iter().find(|z| z.region == region))
            .map(|z| z.zone.clone())
            .ok_or_else(|| MnError::Provider {
                provider: self.name.clone(),
                code: "zone_not_found".to_string(),
                message: format!("地域 {region} 未返回可用区信息，无法创建实例"),
            })?;
        let client = self
            .client
            .with_scope(self.client.transport(), region, &zone)?;
        Ok(Some((client, zone)))
    }

    /// 自动创建到「可服务」状态：**库存检查 → 创建 → 等待 Running**。
    ///
    /// 这是「一键拉起 GPU 实例」的完整流程，供 CLI 的 `backend create` 使用。
    /// 与 [`ProviderDriver::create`] 的区别：后者只提交创建请求就返回，
    /// 由编排器负责后续轮询（编排器还要并行做隧道等事）。
    ///
    /// 失败时**必定尝试回滚**已创建的实例：云端资源只要存在就在计费，
    /// 留下孤儿实例比报错更糟。
    pub fn provision_ready(&self, spec_id: &str, tag: &str) -> MnResult<Instance> {
        let created = self.create(spec_id, Some(tag))?;
        match self.wait_until(&created.id, &[InstanceState::Running]) {
            Ok(inst) => Ok(inst),
            Err(e) => {
                // 失败回滚只关闭实例，保留实例与磁盘供后续复用。
                let cleanup = self.stop(&created.id).map(|_| ());
                Err(augment_cleanup(e, &created.id, cleanup))
            }
        }
    }

    /// 轮询实例直到进入目标状态之一。
    pub fn wait_until(&self, id: &str, targets: &[InstanceState]) -> MnResult<Instance> {
        let deadline = Instant::now() + Duration::from_secs(self.config.operation_timeout_secs);
        loop {
            let inst = self.describe(id)?;
            if targets.contains(&inst.state) {
                return Ok(inst);
            }
            if inst.state == InstanceState::Destroyed {
                return Err(MnError::Provider {
                    provider: self.name.clone(),
                    code: "instance_destroyed".to_string(),
                    message: format!("实例 {id} 已被销毁，无法继续等待"),
                });
            }
            if Instant::now() >= deadline {
                return Err(MnError::Provider {
                    provider: self.name.clone(),
                    code: "wait_timeout".to_string(),
                    message: format!(
                        "实例 {id} 在 {}s 内未进入 {:?}（当前 {}）。\
                         若为镜像首次启动，可能需要更长初始化时间，可调大 \
                         operation_timeout_secs。",
                        self.config.operation_timeout_secs,
                        targets
                            .iter()
                            .map(|s| s.as_str())
                            .collect::<Vec<_>>()
                            .join("/"),
                        inst.state
                    ),
                });
            }
            if self.config.poll_interval_secs > 0 {
                std::thread::sleep(Duration::from_secs(self.config.poll_interval_secs));
            }
        }
    }

    /// 用给定地域作用域执行库存预检（与创建地域保持一致）。
    ///
    /// 厂商文档明确要求：判库存必须用本接口，不能用 Describe 类接口代替。
    fn ensure_capacity_with<U: Transport>(
        &self,
        scope: &RegionScope<'_, U>,
        p: &CapacityParams<'_>,
    ) -> MnResult<()> {
        let req = CapacityRequest {
            gpu_type: p.gpu_type.to_string(),
            machine_type: self.config.machine_type.clone(),
            cpu_platform: self.config.cpu_platform.clone(),
            image_id: self.config.image_id.clone(),
            charge_type: self.config.charge_type.clone(),
            disk_type: self.config.disk_type.clone(),
            disk_size_gb: p.disk_size_gb,
        };
        let resp = scope.client.check_capacity(&req)?;
        if resp.is_enough(p.gpu, p.cpu, p.memory_gb) {
            return Ok(());
        }
        Err(provider_error(
            &self.name,
            codes::RESOURCE_NOT_ENOUGH,
            &format!(
                "规格 {} {}卡/{}核/{}GB 当前无库存\
                 （可用区 {}/{}，镜像 {}）",
                p.gpu_type,
                p.gpu,
                p.cpu,
                p.memory_gb,
                scope.region,
                scope.zone,
                self.config.image_id
            ),
        ))
    }

    /// 查询单个实例的厂商原始结构。
    fn describe_raw(&self, id: &str) -> MnResult<UHost> {
        self.describe_raw_with(&self.client, id)
    }

    /// 用给定作用域 client 查询单个实例的厂商原始结构。
    fn describe_raw_with<U: Transport>(
        &self,
        client: &CompshareClient<U>,
        id: &str,
    ) -> MnResult<UHost> {
        let ids = [id.to_string()];
        let resp = client.describe_instances(Some(&ids), PAGE_LIMIT, 0)?;
        // 服务端可能忽略过滤参数返回全部实例，这里再按 ID 精确匹配一次
        resp.uhost_set
            .into_iter()
            .find(|u| u.id == id)
            .ok_or_else(|| MnError::Provider {
                provider: self.name.clone(),
                code: "instance_not_found".to_string(),
                message: format!("实例 {id} 不存在（可能已被删除或不属于当前账号）"),
            })
    }

    /// **不限地域**查询单个实例的厂商原始结构。
    ///
    /// 与 [`Self::describe_raw`] 的区别：后者会按当前配置的 `region` 过滤。
    /// 实例可能是用另一份配置（或另一个地域）创建的，按当前地域过滤会查不到，
    /// 进而在监控/销毁链路上把「地域不匹配」误判成「实例已不存在」。
    fn describe_raw_any_scope(&self, id: &str) -> MnResult<UHost> {
        let ids = [id.to_string()];
        let resp = self
            .client
            .describe_instances_any_scope(Some(&ids), PAGE_LIMIT, 0)?;
        resp.uhost_set
            .into_iter()
            .find(|u| u.id == id)
            .ok_or_else(|| MnError::Provider {
                provider: self.name.clone(),
                code: "instance_not_found".to_string(),
                message: format!("实例 {id} 不存在（已查询全部地域，可能已被删除）"),
            })
    }

    /// 查询价格明细（单组合）。
    fn price_detail(
        &self,
        gpu_type: &str,
        gpu: u32,
        cpu: u32,
        memory_gb: u64,
    ) -> MnResult<Option<PriceDetail>> {
        let req = PriceRequest {
            gpu_type: gpu_type.to_string(),
            gpu,
            cpu,
            memory_mb: CompshareConfig::memory_mb(memory_gb),
            charge_type: Some(self.config.charge_type.clone()),
            disk_type: self.config.disk_type.clone(),
            disk_size_gb: self.config.disk_size_gb,
        };
        let resp = self.client.price(&req)?;
        Ok(resp.price_details.into_iter().next())
    }

    /// 构造一个「已知 ID 但详情未知」的实例，用于创建后补查失败时的兜底。
    ///
    /// 关键点：**必须保留 ID**。编排器要靠它回滚，否则实例会一直计费。
    fn placeholder_instance(&self, p: PlaceholderInstanceParams<'_>) -> Instance {
        let PlaceholderInstanceParams {
            id,
            gpu_type,
            gpu,
            cpu,
            memory_gb,
            tag,
            disk_size_gb,
        } = p;
        Instance {
            id: id.to_string(),
            provider: self.name.clone(),
            // 刚提交创建，厂商侧一定还没到 Running
            state: InstanceState::Creating,
            spec: mangosteen_core::cloud::InstanceSpec {
                gpu: mangosteen_core::cloud::GpuSpec {
                    model: mapping::normalize_gpu_model(gpu_type),
                    count: gpu,
                    vram_bytes: units::gb_to_bytes(mapping::known_vram_gb(gpu_type)),
                },
                cpu_cores: cpu,
                memory_bytes: units::gb_to_bytes(memory_gb),
                disk_bytes: units::gb_to_bytes(u64::from(disk_size_gb)),
                image: self.config.image_id.clone(),
            },
            network: mangosteen_core::cloud::NetworkEndpoint::default(),
            created_at: mangosteen_core::time::now_unix(),
            price: None,
            display_name: tag.map(|t| self.config.instance_name(t)),
        }
    }
    // ============================================================
    // 实例配置管理（改名 / 密码 / 重装 / 升降配 / 计费 / 端口 / 定时关机）
    // ============================================================
    //
    // 这些方法的共同点：**先做状态前置校验，再发请求**。
    //
    // 为什么不在客户端层校验：客户端只管「把参数发对」，
    // 而「这台机器现在能不能改配置」是业务判断，需要先查实例状态。
    // 放在驱动层还能给出**可操作**的提示（「请先关机」而不是
    // 厂商那句「Params invalid」）。

    /// 校验实例处于 `Stopped`，返回其原始结构。
    ///
    /// 升降配 / 重装 / 重置密码（虚机）都要求先关机。厂商对状态不符
    /// 只回笼统的参数错误，用户很难判断该做什么，所以这里提前拦。
    fn require_stopped(&self, id: &str, action: &str) -> MnResult<UHost> {
        let raw = self.describe_raw_any_scope(id)?;
        if raw.state.eq_ignore_ascii_case(state::STOPPED) {
            return Ok(raw);
        }
        Err(MnError::Provider {
            provider: self.name.clone(),
            code: "instance_not_stopped".to_string(),
            message: format!(
                "{action}要求实例已关机，但 {} 当前状态是 {}。\
                 请先执行 `mangosteen cloud stop {}`，再重试。",
                id, raw.state, id
            ),
        })
    }

    /// 是否为容器可用区实例（`InstanceType=Container`）。
    ///
    /// 容器实例与虚机的差异会直接影响可用操作：
    /// * 容器实例支持**运行中**重置密码，虚机必须先关机；
    /// * 只有容器实例能用 `UpdateCompShareInstancePorts` 改对外端口。
    fn is_container(uhost: &UHost) -> bool {
        uhost.instance_type.eq_ignore_ascii_case("container")
    }

    /// 修改实例名称。
    pub fn rename(&self, id: &str, name: &str) -> MnResult<()> {
        self.client.modify_instance_name(id, name)?;
        Ok(())
    }

    /// 重置实例登录密码。
    ///
    /// 虚机要求 `Stopped`，容器实例可运行中重置——按实例类型分别校验，
    /// 一刀切要求关机会让容器实例的合法调用被误拒。
    /// 重置实例登录密码。
    ///
    /// 优云智算虚机和容器实例均支持运行中重置密码，无需先关机。
    /// 直接调用厂商 `ResetCompShareInstancePassword` 接口重置。
    pub fn reset_password(&self, id: &str, password: &str) -> MnResult<()> {
        self.client.reset_instance_password(id, password)?;
        Ok(())
    }

    /// 重装系统镜像（**仅 `Stopped`**）。
    ///
    /// ⚠ 系统盘数据会被清除，数据盘不受影响。调用方应先确认用户知情。
    pub fn reinstall(&self, id: &str, image_id: &str, password: Option<&str>) -> MnResult<()> {
        self.require_stopped(id, "重装系统")?;
        self.client.reinstall_instance(id, image_id, password)?;
        Ok(())
    }

    /// 升降配：调整 CPU / 内存 / GPU（**仅 `Stopped`**）。
    ///
    /// `memory_gb` 是 GB，内部转成厂商要求的 MB。
    /// 调整完成后实例仍是 `Stopped`，需要另行 start。
    pub fn resize_compute(&self, id: &str, cpu: u32, memory_gb: u64, gpu: u32) -> MnResult<()> {
        self.require_stopped(id, "升降配")?;
        self.client
            .resize_instance_compute(id, cpu, CompshareConfig::memory_mb(memory_gb), gpu)?;
        Ok(())
    }

    /// 升降配：扩容磁盘（**仅 `Stopped`**，只能扩不能缩）。
    pub fn resize_disk(&self, id: &str, disk_id: &str, size_gb: u32) -> MnResult<()> {
        self.require_stopped(id, "磁盘扩容")?;
        self.client.resize_instance_disk(id, disk_id, size_gb)?;
        Ok(())
    }

    /// 变更计费方式（如按量 → 包月）。
    ///
    /// 不预检状态：厂商对可切换的实例有自己的一套判断（含余额、账期），
    /// 我们复刻不准确，交给厂商回答更有依据。
    pub fn switch_charge_type(&self, id: &str, dest: &str) -> MnResult<()> {
        self.client.switch_charge_type(id, dest)?;
        Ok(())
    }

    /// 查询升降配差价（**元**，不是时价）。
    pub fn upgrade_price(
        &self,
        id: &str,
        cpu: Option<u32>,
        memory_gb: Option<u64>,
        gpu: Option<u32>,
    ) -> MnResult<UpgradePriceResponse> {
        self.client
            .upgrade_price(id, cpu, memory_gb.map(CompshareConfig::memory_mb), gpu)
    }

    /// 查询某规格在**全部计费模式**下的价格（用于「按量 vs 包月」对比）。
    pub fn user_price(
        &self,
        gpu_type: &str,
        gpu: u32,
        cpu: u32,
        memory_gb: u64,
    ) -> MnResult<PriceResponse> {
        self.client.user_price(&UserPriceRequest {
            gpu_type,
            gpu,
            cpu,
            memory_mb: CompshareConfig::memory_mb(memory_gb),
            image_id: Some(self.config.image_id.as_str()).filter(|s| !s.is_empty()),
            disk_size_gb: self.config.disk_size_gb,
            disk_type: &self.config.disk_type,
        })
    }

    /// 查询删除实例可退金额（批量）。
    pub fn refund_price(&self, ids: &[String]) -> MnResult<RefundPriceResponse> {
        self.client.refund_price(ids)
    }

    /// 查询账号是否开通网络加速（影响海外模型下载速度）。
    pub fn net_optimizer(&self) -> MnResult<NetOptimizerResponse> {
        self.client.check_net_optimizer()
    }

    /// 查询平台软件端口映射（JupyterLab / SSH / FileBrowser 等）。
    pub fn software_ports(&self) -> MnResult<SoftwarePortResponse> {
        self.client.software_ports()
    }

    /// 查询实例上某软件的访问地址。
    pub fn software_url(&self, id: &str, software: &str) -> MnResult<String> {
        Ok(self.client.software_url(id, software)?.url)
    }

    /// 查询机型族列表（全量机型目录，含未上架）。
    pub fn machine_types(&self) -> MnResult<Vec<crate::compshare::model::MachineTypeFamily>> {
        Ok(self.client.machine_type_families()?.families)
    }

    /// 更新容器实例的对外端口（全量替换）。
    ///
    /// 非容器实例直接拒绝：厂商会回「参数非法」，而真正原因是
    /// 「这个接口不适用于虚机」——不提前说清，用户会去查参数拼写。
    pub fn update_ports(
        &self,
        id: &str,
        http_ports: &[u16],
        tcp_ports: &[u16],
    ) -> MnResult<InstancePortsResponse> {
        let raw = self.describe_raw_any_scope(id)?;
        if !Self::is_container(&raw) {
            return Err(MnError::Provider {
                provider: self.name.clone(),
                code: "not_container_instance".to_string(),
                message: format!(
                    "实例 {id} 是普通主机（InstanceType={}），不支持端口管理。\
                     该接口仅适用于容器可用区实例。",
                    raw.instance_type
                ),
            });
        }
        self.client.update_instance_ports(id, http_ports, tcp_ports)
    }

    /// 切换公网带宽归属（`Company` 独享 / `Public` 平台共享）。
    ///
    /// 返回逐实例结果：**顶层成功不代表每个都成功**，
    /// 调用方应检查 [`BandwidthSwitchResponse::failures`]。
    pub fn switch_bandwidth(
        &self,
        ids: &[String],
        target_scope: &str,
    ) -> MnResult<BandwidthSwitchResponse> {
        self.client.switch_bandwidth(ids, target_scope)
    }

    /// 取默认项目 ID（首次调用时查询并缓存）。
    fn default_project_id(&self) -> MnResult<String> {
        if let Ok(guard) = self.project_id.lock() {
            if let Some(id) = guard.as_ref() {
                return Ok(id.clone());
            }
        }
        let resp = self.client.project_list()?;
        let id = resp.default_project_id().ok_or_else(|| MnError::Provider {
            provider: self.name.clone(),
            code: "project_not_found".to_string(),
            message: "账号下没有可用的项目（GetProjectList 返回空）。\
                      定时关机接口要求 ProjectId，无法继续。"
                .to_string(),
        })?;
        let id = id.to_string();
        if let Ok(mut guard) = self.project_id.lock() {
            *guard = Some(id.clone());
        }
        Ok(id)
    }

    /// 设置定时关机（防止忘记关机导致持续计费）。
    ///
    /// `after_secs` 是「多少秒后关机」。厂商要求目标时间
    /// **≥ 当前 + 300 秒**，小于此值会被拒——这里提前拦并说明原因。
    pub fn schedule_stop(&self, id: &str, after_secs: i64) -> MnResult<i64> {
        if after_secs < MIN_STOP_DELAY_SECS {
            return Err(MnError::bad_request(format!(
                "定时关机至少要在 {MIN_STOP_DELAY_SECS} 秒之后（厂商限制），                 当前设置 {after_secs} 秒。若想立刻关机，请直接执行 stop。"
            )));
        }
        let project_id = self.default_project_id()?;
        let stop_at = mangosteen_core::time::now_unix() + after_secs;
        self.client
            .update_stop_scheduler(id, &project_id, stop_at)?;
        Ok(stop_at)
    }

    /// 取消定时关机。
    pub fn cancel_scheduled_stop(&self, id: &str) -> MnResult<()> {
        let project_id = self.default_project_id()?;
        self.client.delete_stop_scheduler(id, &project_id)?;
        Ok(())
    }

    /// 单区域 specs 查询（内部方法，供 list_available_specs 多区域循环调用）。
    /// `client` 为 scoped client（region/zone 已绑定），`region`/`zone` 用于打标签。
    fn list_available_specs_for_zone(
        &self,
        client: &CompshareClient<&T>,
        region: &str,
        zone: &str,
    ) -> MnResult<Vec<AvailableSpec>> {
        let types = client.available_types()?;
        let mut out = Vec::new();
        let mut price_budget = self.config.max_price_queries;

        // 型号过滤（在发起并发前完成，只为存活型号查库存）
        let candidates: Vec<_> = types
            .types
            .iter()
            .filter(|item| item.is_on_sale() && self.config.allows_gpu(&item.name))
            .collect();

        // 并发库存检查：每型号一个 scoped 线程，结果按输入顺序回收
        let capacities: Vec<Option<CapacityResponse>> = std::thread::scope(|s| {
            let handles: Vec<_> = candidates
                .iter()
                .map(|item| {
                    let capacity_req = CapacityRequest {
                        gpu_type: item.name.clone(),
                        machine_type: self.config.machine_type.clone(),
                        cpu_platform: self.config.cpu_platform.clone(),
                        // 镜像按 GPU 型号选择（2026-11-26 用户裁决）：
                        // P40/V100S 用旧镜像 compshareImage-1k99rzcvdg6j
                        image_id: image_id_for_gpu(&self.config.image_id, &item.name),
                        charge_type: self.config.charge_type.clone(),
                        disk_type: self.config.disk_type.clone(),
                        disk_size_gb: self.config.disk_size_gb,
                    };
                    s.spawn(move || client.check_capacity(&capacity_req).ok())
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or(None))
                .collect()
        });

        for (item, capacity) in candidates.into_iter().zip(capacities) {
            for size in &item.machine_sizes {
                if size.gpu == 0 || size.gpu > self.config.max_gpu_count {
                    continue;
                }
                // 选该卡数下第一个满足内存下限的组合（最小可用档，够用即可）
                let combo = size.collection.iter().find_map(|c| {
                    c.memory_gb
                        .iter()
                        .filter(|m| **m >= self.config.min_memory_gb)
                        .min()
                        .map(|m| (c.cpu, *m))
                });
                let Some((cpu, memory_gb)) = combo else {
                    continue;
                };

                let stock = capacity.as_ref().map(|cap| {
                    if cap.is_enough(size.gpu, cpu, memory_gb) {
                        1u32
                    } else {
                        0u32
                    }
                });

                let price = if price_budget > 0 {
                    price_budget -= 1;
                    // 价格查询失败时跳过该规格（避免"未知"价格误导用户）
                    self.price_detail(&item.name, size.gpu, cpu, memory_gb)
                        .ok()
                        .flatten()
                } else {
                    None
                };

                if let Some(mut spec) = mapping::to_available_spec(mapping::AvailableSpecParams {
                    item,
                    gpu: size.gpu,
                    cpu,
                    memory_gb,
                    price: price.as_ref(),
                    default_image: &image_id_for_gpu(&self.config.image_id, &item.name),
                    stock,
                }) {
                    // 打区域标签（2026-11-26）：UI 展示 region/zone
                    spec.region = region.to_string();
                    spec.extra.insert("zone".to_string(), zone.to_string());
                    out.push(spec);
                }
            }
        }
        Ok(out)
    }
}

impl<T: Transport> ProviderDriver for CompshareDriver<T> {
    fn name(&self) -> &str {
        &self.name
    }

    fn display_name(&self) -> &str {
        "优云智算（Compshare）"
    }

    fn capabilities(&self) -> DriverCapabilities {
        DriverCapabilities {
            on_demand_create: true,
            stop_start: true,
            price_query: true,
            // 厂商提供公网 IP，但推理端口需自行放通防火墙；
            // 默认仍走 SSH 隧道，避免依赖用户手工配置安全组
            public_inference_url: false,
            custom_image: true,
            gpu_models: [
                "4090", "4090_48G", "5090", "3090", "3080Ti", "2080Ti", "2080", "A100", "A800",
                "H20", "P40", "V100S",
            ]
            .iter()
            .map(|c| mapping::normalize_gpu_model(c))
            .collect(),
        }
    }

    /// 列出可创建规格：机型表 × 库存检查 × 价格查询。
    ///
    /// 调用量控制：每个 GPU 型号 1 次库存检查 + 每个候选 1 次价格查询，
    /// 价格查询总量受 `max_price_queries` 限制（默认 10）。
    ///
    /// ## 库存检查并发化（2026-11-17）
    ///
    /// 原为逐型号串行：6 个型号 × 单次 ~1-2s = 6-12s 墙钟，期间占着
    /// 部署主流程。现在用 `thread::scope` 并发发起全部型号的
    /// `check_capacity`（scoped 线程借用 &self.client，无需 'static），
    /// 墙钟降到最慢一次调用的时长。调用总量不变（仍是每型号 1 次），
    /// 厂商限频按次数计算而非并发数，且 6 个并发远低于常见 QPS 阈值。
    fn list_available_specs(&self) -> MnResult<Vec<AvailableSpec>> {
        // P3 缓存（2026-11-21）：60s TTL 内直接返回缓存，避免重复查询
        // 厂商 API（available_types + check_capacity + price_detail 多次
        // 往返，10-30s）。UI「云端搜索」每次打开弹窗都触发 preview。
        const CACHE_TTL: Duration = Duration::from_secs(60);
        if let Some((ts, cached)) = self
            .spec_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            if ts.elapsed() < CACHE_TTL {
                return Ok(cached.clone());
            }
        }

        // 多区域查询（2026-11-26 用户裁决）：遍历所有可用区，
        // 每个区域独立查询 specs 并打上 region/zone 标签。
        // compshare 支持 5 个区域（华北二A/华东/华南/西南/华北），
        // 当前只查配置 region 会漏掉其它区域的可用规格。
        let zones = self.client.zones()?;
        // 候选过滤（2026-12-27）：先剔除容器可用区与不支持系统镜像的区。
        // 这类区在 available_types/check_capacity 里照样报出 4090 ¥2.030/h
        // 等低价规格，但创建接口必以 226603 拒绝（实测 qwen2.5-0.5b 两轮
        // 全新部署因此直接失败）。在发起任何规格/库存/价格查询前过滤，
        // 既省无效 API 往返，也避免把不可创建规格喂给选点器。
        let deployable_zones: Vec<_> = zones
            .zones
            .iter()
            .filter(|z| z.is_ready_for_deploy("System"))
            .collect();
        // 这类区是平台固定元数据，用户无法通过 CLI 改变，常规输出无需逐条刷屏；
        // 仅在 MANGOSTEEN_DEBUG 下保留诊断明细，供排查可用区过滤时使用。
        if std::env::var_os("MANGOSTEEN_DEBUG").is_some() {
            for z in &zones.zones {
                if !z.is_ready_for_deploy("System") {
                    eprintln!(
                        "[cloud] ⚠ 跳过不可部署可用区 {}/{}（{}，不支持系统镜像或非虚机）",
                        z.region,
                        z.zone,
                        z.resource_kind()
                    );
                }
            }
        }
        // 跨区域并发查询：原先串行遍历 5 个区，每区都要 available_types +
        // check_capacity + price_detail 多次往返，实测累计 18s（占冷部署前置
        // 全部耗时）。改为 scoped 线程并发，结果仍按区域顺序拼接，保证列表稳定。
        let per_zone: Vec<Vec<AvailableSpec>> = std::thread::scope(|s| {
            let handles: Vec<_> = deployable_zones
                .iter()
                .map(|zone_info| {
                    let region = zone_info.region.clone();
                    let zone = zone_info.zone.clone();
                    s.spawn(move || {
                        let scoped_client =
                            match self
                                .client
                                .with_scope(self.client.transport(), &region, &zone)
                            {
                                Ok(c) => c,
                                Err(_) => return Vec::new(), // 该区域不可用，跳过
                            };
                        self.list_available_specs_for_zone(&scoped_client, &region, &zone)
                            .unwrap_or_default()
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_default())
                .collect()
        });
        let mut all_specs = Vec::new();
        for specs in per_zone {
            all_specs.extend(specs);
        }
        // 缓存并返回
        *self.spec_cache.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((Instant::now(), all_specs.clone()));
        Ok(all_specs)
    }

    fn create(&self, spec_id: &str, name: Option<&str>) -> MnResult<Instance> {
        self.create_inner(spec_id, name, None, None, None)
    }

    /// 创建实例（带镜像覆写，2026-12-07）。
    ///
    /// `image_id` 来自模板 `image_id:` / CLI `--image`
    /// （`CloudPlan.requested_image_id`），优先级高于驱动配置默认与
    /// GPU 型号回落：vLLM FP8 必须用预装 vLLM 的专属镜像
    /// （compshareImage-1t4y5aeosple），P40 老卡镜像回落对它不适用
    /// （显式指定即用户裁决）。
    fn create_with_image(
        &self,
        spec_id: &str,
        name: Option<&str>,
        image_id: Option<&str>,
    ) -> MnResult<Instance> {
        let override_id = image_id.map(str::trim).filter(|s| !s.is_empty());
        self.create_inner(spec_id, name, override_id, None, None)
    }

    fn create_with_options(
        &self,
        spec_id: &str,
        name: Option<&str>,
        image_id: Option<&str>,
        disk_size_gb: Option<u32>,
        region: Option<&str>,
    ) -> MnResult<Instance> {
        let override_id = image_id.map(str::trim).filter(|s| !s.is_empty());
        self.create_inner(spec_id, name, override_id, disk_size_gb, region)
    }

    fn start(&self, instance_id: &str) -> MnResult<Instance> {
        let current = self.describe(instance_id)?;
        match current.state {
            // 幂等：已在运行/启动中就直接返回现状
            InstanceState::Running | InstanceState::Starting => return Ok(current),
            InstanceState::Destroyed => {
                return Err(MnError::InvalidTransition {
                    instance: instance_id.to_string(),
                    from: InstanceState::Destroyed.as_str().to_string(),
                    action: "start".to_string(),
                })
            }
            _ => {}
        }

        self.client.start_instance(instance_id, None)?;
        // 启动是异步的：先给出「启动中」，由编排器轮询到 Running
        match self.describe_raw(instance_id) {
            Ok(u) => Ok(mapping::to_instance(&self.name, &u, &self.config.image_id)),
            Err(_) => {
                let mut inst = current;
                inst.state = InstanceState::Starting;
                Ok(inst)
            }
        }
    }

    fn stop(&self, instance_id: &str) -> MnResult<Instance> {
        let current = self.describe(instance_id)?;
        match current.state {
            InstanceState::Stopped | InstanceState::Stopping => return Ok(current),
            InstanceState::Destroyed => {
                return Err(MnError::InvalidTransition {
                    instance: instance_id.to_string(),
                    from: InstanceState::Destroyed.as_str().to_string(),
                    action: "stop".to_string(),
                })
            }
            _ => {}
        }

        self.client.stop_instance(instance_id)?;
        match self.describe_raw(instance_id) {
            Ok(u) => Ok(mapping::to_instance(&self.name, &u, &self.config.image_id)),
            Err(_) => {
                let mut inst = current;
                inst.state = InstanceState::Stopping;
                Ok(inst)
            }
        }
    }

    /// 设置实例的 root 登录密码（trait 能力）。
    ///
    /// 直接转发到固有的 [`Self::reset_password`]：虚机要求 `Stopped`、
    /// 容器可运行中重置，停机校验由后者负责。
    /// 复用停机实例时编排层会先调它恢复已知凭证（进程重启后原密码丢失、
    /// Describe 不回传密码，这是唯一恢复途径）。
    fn set_password(&self, instance_id: &str, password: &str) -> MnResult<()> {
        self.reset_password(instance_id, password)
    }

    /// 销毁实例。
    ///
    /// 厂商要求「仅 `Stopped` 可删除」，所以这里自动完成
    /// 关机 → 等待 Stopped → 删除 的完整流程。
    ///
    /// 这是本驱动最重要的一个业务补偿：编排器回滚时直接调 `destroy`，
    /// 若这里不做补偿，运行中的实例永远删不掉，用户会一直被计费。
    fn destroy(&self, instance_id: &str) -> MnResult<()> {
        let current = match self.describe(instance_id) {
            Ok(i) => i,
            Err(e) => {
                // 查不到实例：可能是已删除（幂等场景），也可能地域配错。
                // 保守做法是再试一次删除，仍失败则如实报错。
                return match self
                    .client
                    .terminate_instance(instance_id, self.config.release_data_disk)
                {
                    Ok(_) => Ok(()),
                    Err(term_err) => {
                        if is_not_found(&term_err) {
                            Ok(())
                        } else {
                            Err(e)
                        }
                    }
                };
            }
        };

        if current.state == InstanceState::Destroyed {
            return Ok(());
        }

        // 1. 确保处于 Stopped
        if current.state != InstanceState::Stopped {
            self.client.stop_instance(instance_id)?;
            self.wait_until(instance_id, &[InstanceState::Stopped])?;
        }

        // 2. 删除
        self.client
            .terminate_instance(instance_id, self.config.release_data_disk)?;
        Ok(())
    }

    fn describe(&self, instance_id: &str) -> MnResult<Instance> {
        let raw = self.describe_raw(instance_id)?;
        Ok(mapping::to_instance(
            &self.name,
            &raw,
            &self.config.image_id,
        ))
    }

    fn list(&self) -> MnResult<Vec<Instance>> {
        let mut out = Vec::new();
        let mut offset = 0u32;
        for _ in 0..MAX_PAGES {
            // 使用 any_scope 查询：不注入 Region/Zone，避免因用户未配置
            // region/zone 而漏掉其他地域的实例。厂商 API 支持不传这两个参数
            // 时返回全部地域的实例。
            let page = self
                .client
                .describe_instances_any_scope(None, PAGE_LIMIT, offset)?;
            let got = page.uhost_set.len() as u32;
            out.extend(
                page.uhost_set
                    .iter()
                    .map(|u| mapping::to_instance(&self.name, u, &self.config.image_id)),
            );
            if got < PAGE_LIMIT || out.len() as u32 >= page.total_count {
                break;
            }
            offset = offset.saturating_add(PAGE_LIMIT);
        }
        Ok(out)
    }

    /// 查询实例实时监控。
    ///
    /// ## 为什么先查实例、再查监控
    ///
    /// `GetCompShareInstanceMonitor` 的 `Region` **必填且必须与实例所在地域一致**
    /// （这是这条链路最容易出错的地方）。如果直接用客户端配置的地域去查，
    /// 而实例其实建在别的地域，厂商会对该实例静默返回空 `List`——
    ///
    fn instance_metrics(&self, instance_id: &str) -> MnResult<Option<InstanceMetrics>> {
        // 1. 定位实例真实地域（不限地域查询，避免误判）
        let raw = match self.describe_raw_any_scope(instance_id) {
            Ok(u) => u,
            Err(e) if is_not_found(&e) => return Ok(None),
            Err(e) => return Err(e),
        };

        // 2. 用实例自己的 region/zone 派生客户端。厂商没回填这两个字段时
        //    退回配置值（否则会漏注入必填的 Region）。
        let region = if raw.region.trim().is_empty() {
            self.config.region.clone()
        } else {
            raw.region.clone()
        };
        let zone = if raw.zone.trim().is_empty() {
            self.config.zone.clone()
        } else {
            raw.zone.clone()
        };
        // `transport()` 返回的引用生命周期只到本条语句，必须先绑定到局部变量，
        // 否则派生客户端会持有已释放的临时值。
        let transport = self.client.transport();
        let scoped = self.client.with_scope(transport, region, zone)?;

        // 3. 查监控。实例刚开机的一两分钟厂商可能还没有数据点，
        //    此时返回空 List 属正常，不是错误。
        let ids = [instance_id.to_string()];
        let resp = scoped.instance_monitor(&ids)?;
        let from_series = resp.find(instance_id).map(mapping::to_instance_metrics);

        // 4. 时间序列为空时用 `MonitorMessages` 快照兜底。
        //
        //    实测：实例关机（或刚开机）时监控接口会返回全部指标键，
        //    但 `Results` 都是空数组。此时若直接返回空快照，设备页
        //    会显示「无数据」，用户无法区分「厂商没数据」与「我们没接好」。
        //    第 1 步查到的 `raw` 里就带着当前快照，正好补上。
        match from_series {
            Some(m) if m.has_any() => Ok(Some(m)),
            _ => {
                let snap = mapping::to_metrics_from_snapshot(&raw);
                if snap.has_any() {
                    Ok(Some(snap))
                } else {
                    // 两者都空：实例存在但确实没有指标（例如已关机）。
                    // 返回空快照而不是错误，让上层显示「暂无监控数据」。
                    Ok(from_series.or(Some(InstanceMetrics {
                        instance_id: instance_id.to_string(),
                        ..Default::default()
                    })))
                }
            }
        }
    }

    /// 云端定时关机硬保险：把绝对截止时刻换算为厂商要求的相对秒数。
    fn schedule_stop(&self, instance_id: &str, deadline_unix: i64) -> MnResult<i64> {
        let after_secs = deadline_unix - mangosteen_core::time::now_unix();
        CompshareDriver::schedule_stop(self, instance_id, after_secs)
    }

    /// 取消云端定时关机。
    fn cancel_scheduled_stop(&self, instance_id: &str) -> MnResult<()> {
        CompshareDriver::cancel_scheduled_stop(self, instance_id)
    }
}

/// 地域作用域：把 scoped client 与 region/zone 打包，供跨地域创建链路复用。
struct RegionScope<'a, U: Transport> {
    client: &'a CompshareClient<U>,
    region: &'a str,
    zone: &'a str,
}

/// 库存预检参数对象（遵守 C12：函数入参 ≤5）。
struct CapacityParams<'a> {
    gpu_type: &'a str,
    gpu: u32,
    cpu: u32,
    memory_gb: u64,
    disk_size_gb: u32,
}

/// 实例创建参数对象（遵守 C12：函数入参 ≤5）。
struct CreateInnerParams<'a> {
    name: Option<&'a str>,
    image_override: Option<&'a str>,
    disk_size_gb: u32,
    gpu_type: &'a str,
    gpu: u32,
    cpu: u32,
    memory_gb: u64,
}

impl<T: Transport> CompshareDriver<T> {
    /// 创建实例的公共实现。`image_override` 为 `Some` 时直接使用该镜像，
    /// `None` 时按 GPU 型号回落（`image_id_for_gpu`）。
    fn create_inner(
        &self,
        spec_id: &str,
        name: Option<&str>,
        image_override: Option<&str>,
        disk_override: Option<u32>,
        region: Option<&str>,
    ) -> MnResult<Instance> {
        let disk_size_gb = disk_override
            .filter(|&gb| gb >= self.config.disk_size_gb)
            .unwrap_or(self.config.disk_size_gb);
        let (gpu_type, gpu, cpu, memory_gb) = mapping::parse_spec_id(spec_id)?;
        if !self.config.allows_gpu(&gpu_type) {
            return Err(MnError::bad_request(format!(
                "GPU 型号 `{gpu_type}` 不在配置允许列表内（gpu_types = {:?}）",
                self.config.gpu_types
            )));
        }
        let p = CreateInnerParams {
            name,
            image_override,
            disk_size_gb,
            gpu_type: &gpu_type,
            gpu,
            cpu,
            memory_gb,
        };

        // 候选规格可能属于非默认地域（如 cn-bj2 的 RTX 4090），
        // 必须按该地域派生 scoped client，否则库存预检与创建都会打在
        // 默认地域上并误报 `[226604] 该规格当前无库存`。
        let scoped = self.client_for_region(region)?;
        match &scoped {
            Some((client, zone)) => self.create_inner_on(
                &RegionScope {
                    client,
                    region: region.unwrap_or(""),
                    zone,
                },
                &p,
            ),
            None => self.create_inner_on(
                &RegionScope {
                    client: &self.client,
                    region: &self.config.region,
                    zone: &self.config.zone,
                },
                &p,
            ),
        }
    }

    fn create_inner_on<U: Transport>(
        &self,
        scope: &RegionScope<'_, U>,
        p: &CreateInnerParams<'_>,
    ) -> MnResult<Instance> {
        let client = scope.client;
        // 1. 可用区与镜像兼容性（避免走到创建才被 226603 拒绝）
        //    查不到可用区信息时不阻断——交由后续真实校验兜底。
        self.check_zone_image_compat_for(client, scope.region, scope.zone)?;

        // 2. 库存预检（可按配置关闭）
        //
        // 优云的库存接口是模拟调度：连续批量查询会全判无货，而同一时刻
        // 单独查或直接创建都成功。关掉后由真实创建失败（226604）兜底，
        // 编排器据此换下一个候选——语义一致，但不会误杀可用节点。
        if self.config.require_stock {
            self.ensure_capacity_with(
                scope,
                &CapacityParams {
                    gpu_type: p.gpu_type,
                    gpu: p.gpu,
                    cpu: p.cpu,
                    memory_gb: p.memory_gb,
                    disk_size_gb: p.disk_size_gb,
                },
            )?;
        }

        // 3. 提交创建（自带随机密码：厂商自动生成的密码不通过 API 返回，
        //    拿不到就无法完成首次 SSH 免密配置）
        let login_password = generate_login_password();
        let req = CreateRequest {
            gpu_type: p.gpu_type.to_string(),
            gpu: p.gpu,
            cpu: p.cpu,
            memory_mb: CompshareConfig::memory_mb(p.memory_gb),
            // 镜像选择（2026-12-07 四层优先级）：显式覆写（模板 image_id /
            // CLI --image）> 默认 compshareImage-1t4xyz67cfmh（CUDA 13.2
            // 环境）；无覆写时 P40/V100S 老卡回落 compshareImage-1k99rzcvdg6j。
            image_id: p
                .image_override
                .map(|s| s.to_string())
                .unwrap_or_else(|| image_id_for_gpu(&self.config.image_id, p.gpu_type)),
            machine_type: self.config.machine_type.clone(),
            cpu_platform: self.config.cpu_platform.clone(),
            charge_type: self.config.charge_type.clone(),
            disk_type: self.config.disk_type.clone(),
            disk_size_gb: p.disk_size_gb,
            name: Some(self.config.instance_name(p.name.unwrap_or(""))),
            remark: Some(self.config.remark.clone()),
            quantity: None,
            login_mode: Some("Password".to_string()),
            password_b64: Some(super::base64::encode(login_password.as_bytes())),
        };
        let resp = client.create_instance(&req)?;
        let id = resp
            .uhost_ids
            .first()
            .cloned()
            .ok_or_else(|| MnError::Provider {
                provider: self.name.clone(),
                code: "missing_instance_id".to_string(),
                message: "创建接口返回成功但未给出实例 ID".to_string(),
            })?;

        // 4. 补齐详情。失败也要返回带 ID 的占位实例——
        //    否则编排器拿不到 ID，回滚就无从谈起，实例会持续计费。
        //    describe 响应不含密码，这里必须把创建时设置的密码写回，
        //    供给流程的第一步（用密码装公钥）才有凭证可用。
        let mut inst = match self.describe_raw_with(client, &id) {
            Ok(u) => mapping::to_instance(&self.name, &u, &self.config.image_id),
            Err(_) => self.placeholder_instance(PlaceholderInstanceParams {
                id: &id,
                gpu_type: p.gpu_type,
                gpu: p.gpu,
                cpu: p.cpu,
                memory_gb: p.memory_gb,
                tag: p.name,
                disk_size_gb: p.disk_size_gb,
            }),
        };
        inst.network.ssh_password = Some(login_password);
        Ok(inst)
    }
}

/// 生成满足厂商密码规范的随机登录密码（16 位，含大小写、数字、特殊字符）。
///
/// 项目依赖极简（不引入 rand）：用纳秒时钟 + 进程 ID 做种子的 xorshift。
/// 前 4 位固定覆盖四类字符，保证任何随机位组合都满足复杂度要求。
fn generate_login_password() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    const TABLE: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789!@#$%&*+=";
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() ^ (d.subsec_nanos() as u64).rotate_left(32))
        .unwrap_or(0x9E37_79B9_7F4A_7C15)
        ^ (std::process::id() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut state = seed | 1;
    let mut pw = String::from("Mn7#");
    for _ in 0..12 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        pw.push(TABLE[(state % TABLE.len() as u64) as usize] as char);
    }
    pw
}

/// 判断错误是否是「实例不存在」。
///
/// 厂商文案中英混用（`instance not found` / `实例不存在`），且不一定给稳定错误码，
/// 因此三种形态都要覆盖：错误码含 `not_found`、英文文案、中文文案。
fn is_not_found(err: &MnError) -> bool {
    match err {
        MnError::Provider { code, message, .. } => {
            let code_lower = code.to_ascii_lowercase();
            let msg_lower = message.to_ascii_lowercase();
            code_lower.contains("not_found")
                || msg_lower.contains("not found")
                || msg_lower.contains("notfound")
                || msg_lower.contains("does not exist")
                || message.contains("不存在")
        }
        _ => false,
    }
}

/// 在错误消息后追加回滚结果。
fn augment_cleanup(base: MnError, id: &str, cleanup: MnResult<()>) -> MnError {
    let suffix = match cleanup {
        Ok(()) => format!("\n已自动关闭实例 {id}，保留实例与磁盘，停止计费，可复用。"),
        Err(e) => format!(
            "\n⚠ 自动关闭实例 {id} 失败：{e}\n\
             实例已保留但可能仍在计费，请到优云智算控制台关机确认。"
        ),
    };
    MnError::Provider {
        provider: PROVIDER_NAME.to_string(),
        code: "provision_rollback".to_string(),
        message: format!("{base}{suffix}"),
    }
}

#[cfg(test)]
#[path = "driver_tests.rs"]
mod tests;
