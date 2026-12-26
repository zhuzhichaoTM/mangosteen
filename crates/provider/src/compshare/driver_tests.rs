use super::*;
use crate::compshare::transport::MockTransport;

fn cfg() -> CompshareConfig {
    CompshareConfig {
        image_id: "img-1".to_string(),
        // 配置校验要求轮询间隔 ≥1 秒（避免打爆厂商接口），
        // 这里取最小合法值，把测试等待控制在 1 秒内
        poll_interval_secs: 1,
        operation_timeout_secs: 1,
        max_price_queries: 2,
        ..Default::default()
    }
}

/// 用默认配置 + 指定传输构造驱动。
///
/// 泛型是为了同时支持两种测试传输：
/// `MockTransport`（固定序列）与 `FakeVendor`（按 Action 路由）。
fn driver<T: Transport>(transport: T) -> CompshareDriver<T> {
    CompshareDriver::new(
        "compshare",
        cfg(),
        Credential::new("pk", "sk").unwrap(),
        transport,
    )
    .unwrap()
}

/// 常用响应体片段
const TYPES: &str = r#"{"RetCode":0,"AvailableInstanceTypes":[
        {"Name":"4090","Zone":"cn-wlcb-01","Status":"Normal",
         "MachineSizes":[{"Gpu":1,"Collection":[{"Cpu":16,"Memory":[64,94]}]},
                         {"Gpu":2,"Collection":[{"Cpu":32,"Memory":[128]}]}],
         "GraphicsMemory":{"Value":24,"Rate":3}},
        {"Name":"A100","Zone":"cn-wlcb-01","Status":"SoldOut",
         "MachineSizes":[{"Gpu":1,"Collection":[{"Cpu":16,"Memory":[64]}]}],
         "GraphicsMemory":{"Value":80,"Rate":5}}
    ]}"#;

const CAPACITY_OK: &str =
    r#"{"RetCode":0,"Specs":[{"Gpu":1,"Cpu":16,"Mem":64,"ResourceEnough":true}]}"#;

const PRICE: &str =
    r#"{"RetCode":0,"PriceDetails":[{"ChargeType":"Postpay","Instance":2.5,"SystemDisks":0.0}]}"#;

const INSTANCE_RUNNING: &str = r#"{"RetCode":0,"TotalCount":1,"UHostSet":[{
        "UHostId":"uhost-1","Name":"mangosteen-11435","State":"Running",
        "CPU":16,"Memory":65536,"GPU":1,"GpuType":"4090","ChargeType":"Postpay",
        "CreateTime":1712563200,"CompShareImageId":"img-1",
        "SshLoginCommand":"ssh root@203.0.113.10 -p 60022",
        "IPSet":[{"IP":"203.0.113.10","Type":"Bgp"}],
        "TotalDiskSpace":100,"InstancePrice":2.5,"DiskPrice":0.0
    }]}"#;

/// 构造指定 ID/状态的单实例 describe 响应。
///
/// 比固定字符串更贴近真实协议：厂商只会返回被查询的那个实例，
/// 用固定 ID 会让「按 ID 精确匹配」这条逻辑测不到。
fn instance_json(id: &str, state: &str) -> String {
    format!(
        r#"{{"RetCode":0,"TotalCount":1,"UHostSet":[{{
                "UHostId":"{id}","Name":"mangosteen-{id}","State":"{state}",
                "CPU":16,"Memory":65536,"GPU":1,"GpuType":"4090","ChargeType":"Postpay",
                "CreateTime":1712563200,"CompShareImageId":"img-1",
                "SshLoginCommand":"ssh root@203.0.113.10 -p 60022",
                "IPSet":[{{"IP":"203.0.113.10","Type":"Bgp"}}],
                "TotalDiskSpace":100,"InstancePrice":2.5,"DiskPrice":0.0
            }}]}}"#
    )
}

/// 可用区响应：当前配置的 cn-wlcb-01 是虚机可用区且支持系统镜像。
const ZONES_OK: &str = r#"{"RetCode":0,"ZoneInfo":[
        {"Region":"cn-wlcb","RegionId":1000039,"Zone":"cn-wlcb-01","ZoneId":10027,
         "Describe":"华北二A","IsPod":false,"UnsupportedImageTypes":[]}
    ]}"#;

/// 按 `Action` 路由的测试传输：每个接口返回各自的响应。
///
/// ## 为什么不用固定响应序列
///
/// `MockTransport::sequence` 依赖「调用顺序完全固定」。一旦驱动内部新增一次
/// 前置查询（例如创建前先查可用区做镜像兼容检查），整个序列就会错位，
/// 导致一堆与被测逻辑无关的失败。
///
/// 按 Action 路由与调用顺序解耦：新增前置查询只需注册它的响应，
/// 不影响其它用例——这也更贴近真实厂商（每个 Action 独立响应）。
struct FakeVendor {
    routes: std::collections::BTreeMap<&'static str, String>,
    recorded: std::sync::Mutex<Vec<String>>,
}

impl FakeVendor {
    /// `overrides` 可按 Action 名覆盖默认响应。
    fn new(overrides: Vec<(&'static str, String)>) -> Self {
        let mut routes = std::collections::BTreeMap::new();
        // 默认：可用区查询返回「当前可用区兼容系统镜像」
        routes.insert("DescribeCompShareSupportZone", ZONES_OK.to_string());
        for (k, v) in overrides {
            routes.insert(k, v);
        }
        Self {
            routes,
            recorded: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// 收到的请求体（按顺序）。
    fn calls(&self) -> Vec<String> {
        self.recorded.lock().map(|v| v.clone()).unwrap_or_default()
    }

    /// 某个 Action 被调用了多少次。
    ///
    /// 同时匹配两种请求体形态：
    /// * 表单：`Action=XXX&...`
    /// * JSON：`{"Action":"XXX",...}`
    ///
    /// 只匹配一种会让「走 JSON 通道的接口」在测试里永远显示「没被调用」，
    /// 从而漏测最关键的那几条（监控、退费、带宽、端口）。
    fn action_count(&self, action: &str) -> usize {
        let form = format!("Action={action}");
        let json = format!("\"Action\":\"{action}\"");
        self.calls()
            .iter()
            .filter(|c| c.contains(&form) || c.contains(&json))
            .count()
    }

    /// 是否调用过某 Action。
    fn called(&self, action: &str) -> bool {
        self.action_count(action) > 0
    }
}

/// 从请求体里提取 `Action`，兼容表单与 JSON 两种形态。
fn extract_action(body: &str) -> String {
    let trimmed = body.trim_start();
    if trimmed.starts_with('{') {
        // JSON：交给 serde 解析，避免手写字符串匹配漏掉转义
        return serde_json::from_str::<serde_json::Value>(trimmed)
            .ok()
            .and_then(|v| {
                v.get("Action")
                    .and_then(|a| a.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_default();
    }
    body.split('&')
        .find_map(|kv| kv.strip_prefix("Action="))
        .unwrap_or("")
        .to_string()
}

impl Transport for FakeVendor {
    fn execute(
        &self,
        req: &crate::compshare::transport::HttpRequest,
    ) -> MnResult<crate::compshare::transport::HttpResponse> {
        let body = req.body.clone().unwrap_or_default();
        // 从请求体里取出 Action。
        //
        // 两种形态都要支持：
        // * 表单：`Action=XXX&...`（key 已排序，Action 在首位）
        // * JSON：`{"Action":"XXX",...}`（带数组参数的接口走这条通道）
        //
        // 只解析表单会让「走 JSON 的接口」在测试里报「未注册 Action ``」，
        // 而那个空字符串很难让人想到是「解析方式不匹配」。
        let action = extract_action(&body);
        self.recorded
            .lock()
            .map_err(|_| MnError::io("vendor lock", &std::io::Error::other("poisoned")))?
            .push(body);
        let resp = self
            .routes
            .get(action.as_str())
            .cloned()
            .ok_or_else(|| MnError::Provider {
                provider: "fake".to_string(),
                code: "unrouted".to_string(),
                message: format!("测试未注册 Action `{action}` 的响应"),
            })?;
        Ok(crate::compshare::transport::HttpResponse::new(200, resp))
    }
}

/// 列举规格用的事件路由：按 Action 路由，与调用顺序解耦。
///
/// `list_available_specs` 自 2026-11-26 起先查可用区（`zones()`），再逐区
/// 查型号/库存/价格——固定序列的 `MockTransport` 会因首个 `zones()` 调用
/// 把 `TYPES` 当可用区响应吃掉而整体错位，故这里必须用 `FakeVendor`。
///
/// `capacity` 可替换库存响应（用于模拟库存接口失败）。
fn spec_routes(capacity: &str) -> FakeVendor {
    FakeVendor::new(vec![
        ("DescribeAvailableCompShareInstanceTypes", TYPES.to_string()),
        ("CheckCompShareResourceCapacity", capacity.to_string()),
        ("GetCompShareInstancePrice", PRICE.to_string()),
    ])
}

/// 测试辅助：比较两个 f64 是否近似相等（容忍浮点误差）。
/// 用于替代 assert_eq! 对 float 的严格比较。
#[cfg(test)]
fn assert_float_eq(actual: f64, expected: f64) {
    if expected.is_nan() {
        assert!(actual.is_nan(), "expected NaN, got {actual}");
    } else if expected.is_infinite() {
        assert_eq!(actual, expected);
    } else {
        assert!(
            (actual - expected).abs() < f64::EPSILON,
            "expected {expected}, got {actual}"
        );
    }
}

#[test]
fn list_specs_aggregates_types_capacity_and_price() {
    // 默认 max_gpu_count = 1（个人场景单卡），故只应得到 1 卡档
    let d = driver(spec_routes(CAPACITY_OK));
    let specs = d.list_available_specs().unwrap();
    assert_eq!(specs.len(), 1, "{specs:?}");
    assert_eq!(specs[0].spec_id, "4090/1x16c/64g");
    assert_float_eq(specs[0].price.per_hour_cny, 2.5);
    assert_eq!(specs[0].stock, Some(1));
    assert_eq!(specs[0].spec.gpu.model, "RTX 4090");
    // A100 售罄（Status=SoldOut），不应出现
    assert!(specs.iter().all(|s| !s.spec.gpu.model.contains("A100")));
}

#[test]
fn list_specs_includes_multi_gpu_when_allowed() {
    let mut c = cfg();
    c.max_gpu_count = 2;
    c.max_price_queries = 4;
    let d = CompshareDriver::new(
        "compshare",
        c,
        Credential::new("pk", "sk").unwrap(),
        spec_routes(CAPACITY_OK),
    )
    .unwrap();
    let specs = d.list_available_specs().unwrap();
    assert_eq!(specs.len(), 2, "{specs:?}");
    assert!(specs.iter().any(|s| s.spec_id == "4090/1x16c/64g"));
    assert!(specs.iter().any(|s| s.spec_id == "4090/2x32c/128g"));
}

#[test]
fn list_specs_respects_price_query_budget() {
    let mut c = cfg();
    c.max_gpu_count = 2;
    // 只允许查 1 次价格：第二档必须是「价格未知」
    c.max_price_queries = 1;
    let d = CompshareDriver::new(
        "compshare",
        c,
        Credential::new("pk", "sk").unwrap(),
        spec_routes(CAPACITY_OK),
    )
    .unwrap();
    let specs = d.list_available_specs().unwrap();
    assert_eq!(specs.len(), 2);
    let unpriced = specs
        .iter()
        .filter(|s| (s.price.per_hour_cny - f64::MAX).abs() < f64::EPSILON)
        .count();
    assert_eq!(unpriced, 1, "超预算的规格应标记为价格未知：{specs:?}");
}

#[test]
fn list_specs_skips_sold_out_and_unlisted_gpu() {
    let mut c = cfg();
    c.gpu_types = vec!["4090".to_string()];
    let d = CompshareDriver::new(
        "compshare",
        c,
        Credential::new("pk", "sk").unwrap(),
        spec_routes(CAPACITY_OK),
    )
    .unwrap();
    let specs = d.list_available_specs().unwrap();
    // 必须非空：否则 all() 在空集合上恒真，测不出「过滤过头」
    assert!(!specs.is_empty(), "4090 在售且在允许列表内，不应被过滤光");
    assert!(specs.iter().all(|s| s.spec.gpu.model.contains("4090")));
}

#[test]
fn list_specs_survives_capacity_query_failure() {
    // 库存接口失败 → 仍返回规格（stock 未知），不阻断列举
    let d = driver(spec_routes(r#"{"RetCode":8433,"Message":"service error"}"#));
    let specs = d.list_available_specs().unwrap();
    assert!(!specs.is_empty());
    assert!(specs.iter().all(|s| s.stock.is_none()));
}

/// 多区域查询（2026-11-26）：每个可用区各查一遍，规格打上 region/zone 标签。
///
/// 只查配置 region 会漏掉其它区域的可用规格；这里用两个可用区验证
/// 「全覆盖 + 标签正确」，并确认每个区都独立走了型号查询。
#[test]
fn list_specs_covers_all_zones_and_tags_region() {
    let vendor = FakeVendor::new(vec![
        (
            "DescribeCompShareSupportZone",
            r#"{"RetCode":0,"ZoneInfo":[
                    {"Region":"cn-wlcb","Zone":"cn-wlcb-01","Describe":"华北二A",
                     "IsPod":false,"UnsupportedImageTypes":[]},
                    {"Region":"cn-sh2","Zone":"cn-sh2-01","Describe":"华东",
                     "IsPod":false,"UnsupportedImageTypes":[]}
                ]}"#
            .to_string(),
        ),
        ("DescribeAvailableCompShareInstanceTypes", TYPES.to_string()),
        ("CheckCompShareResourceCapacity", CAPACITY_OK.to_string()),
        ("GetCompShareInstancePrice", PRICE.to_string()),
    ]);
    let d = driver(vendor);
    let specs = d.list_available_specs().unwrap();
    // 两个区 × 各 1 档（默认单卡）
    assert_eq!(specs.len(), 2, "{specs:?}");
    let regions: std::collections::BTreeSet<&str> =
        specs.iter().map(|s| s.region.as_str()).collect();
    assert_eq!(regions, ["cn-sh2", "cn-wlcb"].into_iter().collect());
    let zones: Vec<&str> = specs
        .iter()
        .filter_map(|s| s.extra.get("zone").map(|z| z.as_str()))
        .collect();
    assert!(
        zones.contains(&"cn-wlcb-01") && zones.contains(&"cn-sh2-01"),
        "{zones:?}"
    );
    // 型号查询应按区各发一次
    assert_eq!(
        d.client()
            .transport()
            .action_count("DescribeAvailableCompShareInstanceTypes"),
        2
    );
}

#[test]
fn create_checks_capacity_first() {
    let vendor = FakeVendor::new(vec![
        ("CheckCompShareResourceCapacity", CAPACITY_OK.to_string()),
        (
            "CreateCompShareInstance",
            r#"{"RetCode":0,"UHostIds":["uhost-new"]}"#.to_string(),
        ),
        // 补查只应返回刚创建的实例
        (
            "DescribeCompShareInstance",
            instance_json("uhost-new", "Install"),
        ),
    ]);
    let d = driver(vendor);
    let inst = d.create("4090/1x16c/64g", Some("11435")).unwrap();
    assert_eq!(inst.id, "uhost-new");
    assert_eq!(inst.provider, "compshare");
    // Install → Creating：镜像还在部署，不可服务
    assert_eq!(inst.state, InstanceState::Creating);

    // 三个必要动作各调用一次
    assert_eq!(
        d.client()
            .transport()
            .action_count("DescribeCompShareSupportZone"),
        1
    );
    assert_eq!(
        d.client()
            .transport()
            .action_count("CheckCompShareResourceCapacity"),
        1
    );
    assert_eq!(
        d.client()
            .transport()
            .action_count("CreateCompShareInstance"),
        1
    );
    assert_eq!(
        d.client()
            .transport()
            .action_count("DescribeCompShareInstance"),
        1
    );

    // 顺序约束：库存检查必须早于创建（厂商要求，且避免无谓下单）
    let calls = d.client().transport().calls();
    let cap_pos = calls
        .iter()
        .position(|c| c.contains("Action=CheckCompShareResourceCapacity"))
        .unwrap();
    let create_pos = calls
        .iter()
        .position(|c| c.contains("Action=CreateCompShareInstance"))
        .unwrap();
    assert!(cap_pos < create_pos, "库存检查必须早于创建：{calls:?}");
}

#[test]
fn create_rejects_incompatible_zone_before_creating() {
    // 可用区不支持系统镜像 → 创建前就拒绝，不发创建请求
    let vendor = FakeVendor::new(vec![(
        "DescribeCompShareSupportZone",
        r#"{"RetCode":0,"ZoneInfo":[{
                "Region":"cn-wlcb","Zone":"cn-wlcb-01","Describe":"华北二A",
                "IsPod":true,"UnsupportedImageTypes":["System","Other"]
            }]}"#
            .to_string(),
    )]);
    let d = driver(vendor);
    let e = d.create("4090/1x16c/64g", None).unwrap_err();
    let msg = e.to_string();
    assert!(msg.contains("不支持系统镜像"), "{msg}");
    // 关键：绝不能发创建请求（避免走到厂商才被 226603 拒绝）
    assert!(
        !d.client().transport().called("CreateCompShareInstance"),
        "镜像不兼容时不应发起创建"
    );
}

#[test]
fn create_proceeds_when_zone_unknown() {
    // 可用区列表查不到当前可用区 → 不阻断，交由真实校验兜底
    let vendor = FakeVendor::new(vec![
        (
            "DescribeCompShareSupportZone",
            r#"{"RetCode":0,"ZoneInfo":[]}"#.to_string(),
        ),
        ("CheckCompShareResourceCapacity", CAPACITY_OK.to_string()),
        (
            "CreateCompShareInstance",
            r#"{"RetCode":0,"UHostIds":["uhost-x"]}"#.to_string(),
        ),
        (
            "DescribeCompShareInstance",
            instance_json("uhost-x", "Install"),
        ),
    ]);
    let d = driver(vendor);
    assert!(d.create("4090/1x16c/64g", None).is_ok());
    assert!(d.client().transport().called("CreateCompShareInstance"));
}

#[test]
fn create_fails_fast_without_capacity() {
    let vendor = FakeVendor::new(vec![(
        "CheckCompShareResourceCapacity",
        r#"{"RetCode":0,"Specs":[{"Gpu":1,"Cpu":16,"Mem":64,"ResourceEnough":false}]}"#.to_string(),
    )]);
    let d = driver(vendor);
    let e = d.create("4090/1x16c/64g", None).unwrap_err();
    assert!(crate::compshare::client::is_capacity_shortage(&e), "{e}");
    // 无库存时绝不能发创建请求（否则会被厂商计费）
    assert!(
        !d.client().transport().called("CreateCompShareInstance"),
        "无库存时不应发起创建"
    );
}

#[test]
fn create_keeps_id_even_when_describe_fails() {
    let vendor = FakeVendor::new(vec![
        ("CheckCompShareResourceCapacity", CAPACITY_OK.to_string()),
        (
            "CreateCompShareInstance",
            r#"{"RetCode":0,"UHostIds":["uhost-orphan"]}"#.to_string(),
        ),
        (
            "DescribeCompShareInstance",
            r#"{"RetCode":8433,"Message":"service error"}"#.to_string(),
        ),
    ]);
    let d = driver(vendor);
    let inst = d.create("4090/1x16c/64g", Some("11435")).unwrap();
    // 关键：ID 必须保留，编排器才能回滚
    assert_eq!(inst.id, "uhost-orphan");
    assert_eq!(inst.state, InstanceState::Creating);
    assert_eq!(inst.spec.gpu.model, "RTX 4090");
    assert_eq!(inst.spec.memory_bytes, 64 << 30);
}

#[test]
fn create_rejects_gpu_outside_allowlist() {
    let mut c = cfg();
    c.gpu_types = vec!["5090".to_string()];
    let d = CompshareDriver::new(
        "compshare",
        c,
        Credential::new("pk", "sk").unwrap(),
        MockTransport::always(200, CAPACITY_OK),
    )
    .unwrap();
    let e = d.create("4090/1x16c/64g", None).unwrap_err();
    assert!(e.to_string().contains("不在配置允许列表"), "{e}");
}

#[test]
fn create_rejects_bad_spec_id() {
    let d = driver(MockTransport::always(200, CAPACITY_OK));
    assert!(d.create("garbage", None).is_err());
}

#[test]
fn start_is_idempotent_when_running() {
    let mock = MockTransport::always(200, INSTANCE_RUNNING);
    let d = driver(mock);
    let inst = d.start("uhost-1").unwrap();
    assert_eq!(inst.state, InstanceState::Running);
    // 已在运行 → 不应发 Start 请求
    assert_eq!(d.client().transport().call_count(), 1);
}

#[test]
fn stop_is_idempotent_when_stopped() {
    let stopped = INSTANCE_RUNNING.replace("Running", "Stopped");
    let mock = MockTransport::always(200, stopped);
    let d = driver(mock);
    let inst = d.stop("uhost-1").unwrap();
    assert_eq!(inst.state, InstanceState::Stopped);
    assert_eq!(d.client().transport().call_count(), 1);
}

#[test]
fn destroy_stops_before_terminate() {
    // describe(Running) → stop → describe(Stopped) → terminate
    let mock = MockTransport::sequence(vec![
        INSTANCE_RUNNING.to_string(),
        r#"{"RetCode":0,"UHostId":"uhost-1"}"#.to_string(),
        INSTANCE_RUNNING.replace("Running", "Stopped"),
        r#"{"RetCode":0,"UHostId":"uhost-1","InRecycle":"Yes"}"#.to_string(),
    ]);
    let d = driver(mock);
    d.destroy("uhost-1").unwrap();

    let bodies: Vec<String> = d
        .client()
        .transport()
        .requests()
        .iter()
        .filter_map(|r| r.body.clone())
        .collect();
    assert_eq!(bodies.len(), 4, "{bodies:?}");
    assert!(bodies[0].contains("DescribeCompShareInstance"));
    assert!(bodies[1].contains("StopCompShareInstance"), "{bodies:?}");
    assert!(bodies[2].contains("DescribeCompShareInstance"));
    // 只有确认 Stopped 之后才发 Terminate
    assert!(
        bodies[3].contains("TerminateCompShareInstance"),
        "{bodies:?}"
    );
    assert!(bodies[3].contains("ReleaseUDisk=true"), "{bodies:?}");
}

#[test]
fn destroy_terminates_directly_when_already_stopped() {
    let mock = MockTransport::sequence(vec![
        INSTANCE_RUNNING.replace("Running", "Stopped"),
        r#"{"RetCode":0,"UHostId":"uhost-1"}"#.to_string(),
    ]);
    let d = driver(mock);
    d.destroy("uhost-1").unwrap();
    let bodies: Vec<String> = d
        .client()
        .transport()
        .requests()
        .iter()
        .filter_map(|r| r.body.clone())
        .collect();
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    assert!(bodies[1].contains("TerminateCompShareInstance"));
    assert!(!bodies.iter().any(|b| b.contains("StopCompShareInstance")));
}

#[test]
fn destroy_is_idempotent_when_instance_missing() {
    // describe 找不到 + terminate 也报不存在 → 视为已销毁
    let mock = MockTransport::sequence(vec![
        r#"{"RetCode":0,"UHostSet":[]}"#.to_string(),
        r#"{"RetCode":1,"Message":"instance not found"}"#.to_string(),
    ]);
    let d = driver(mock);
    assert!(d.destroy("uhost-gone").is_ok());
}

#[test]
fn describe_reports_missing_instance() {
    let d = driver(MockTransport::always(200, r#"{"RetCode":0,"UHostSet":[]}"#));
    let e = d.describe("uhost-x").unwrap_err();
    assert!(e.to_string().contains("不存在"), "{e}");
}

#[test]
fn list_paginates_until_total_reached() {
    // 第 1 页满页（100 条），TotalCount 声明还有更多 → 必须继续翻页
    let page1 = format!(
        r#"{{"RetCode":0,"TotalCount":101,"UHostSet":[{}]}}"#,
        (0..PAGE_LIMIT)
            .map(|i| format!(r#"{{"UHostId":"u-{i}","State":"Running"}}"#))
            .collect::<Vec<_>>()
            .join(",")
    );
    let page2 =
        r#"{"RetCode":0,"TotalCount":101,"UHostSet":[{"UHostId":"last","State":"Stopped"}]}"#;
    let mock = MockTransport::sequence(vec![page1, page2.to_string()]);
    let d = driver(mock);
    let all = d.list().unwrap();
    assert_eq!(all.len(), PAGE_LIMIT as usize + 1);
    assert_eq!(all.last().map(|i| i.id.as_str()), Some("last"));
}

#[test]
fn list_stops_when_first_page_is_partial() {
    // 未满页 → 不应再发第二页请求（减少接口调用）
    let page = r#"{"RetCode":0,"TotalCount":1,"UHostSet":[{"UHostId":"only","State":"Running"}]}"#;
    let d = driver(MockTransport::always(200, page));
    let all = d.list().unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(d.client().transport().call_count(), 1, "不应多翻一页");
}

#[test]
fn capabilities_advertise_documented_gpu_models() {
    let d = driver(MockTransport::always(200, "{}"));
    let c = d.capabilities();
    assert!(c.on_demand_create);
    assert!(c.stop_start);
    assert!(c.price_query);
    assert!(c.gpu_models.contains(&"RTX 4090".to_string()));
    assert!(c.gpu_models.contains(&"A100".to_string()));
    assert_eq!(d.display_name(), "优云智算（Compshare）");
    assert_eq!(d.name(), "compshare");
}

#[test]
fn provision_ready_rolls_back_on_timeout() {
    // create 成功但实例一直 Stopped（永不 Running）→ 超时 → 自动销毁
    let vendor = FakeVendor::new(vec![
        ("CheckCompShareResourceCapacity", CAPACITY_OK.to_string()),
        (
            "CreateCompShareInstance",
            r#"{"RetCode":0,"UHostIds":["uhost-1"]}"#.to_string(),
        ),
        // 回滚时查询实例状态后关闭，保留实例与磁盘供后续复用。
        (
            "DescribeCompShareInstance",
            instance_json("uhost-1", "Stopped"),
        ),
        (
            "DescribeCompShareInstance",
            instance_json("uhost-1", "Stopped"),
        ),
        (
            "DescribeCompShareInstance",
            instance_json("uhost-1", "Stopped"),
        ),
        (
            "DescribeCompShareInstance",
            instance_json("uhost-1", "Stopped"),
        ),
        (
            "DescribeCompShareInstance",
            instance_json("uhost-1", "Stopped"),
        ),
        (
            "StopCompShareInstance",
            r#"{"RetCode":0,"UHostId":"uhost-1"}"#.to_string(),
        ),
    ]);
    let d = driver(vendor);
    let e = d.provision_ready("4090/1x16c/64g", "11435").unwrap_err();
    let s = e.to_string();
    assert!(
        s.contains("未进入") || s.contains("自动关闭") || s.contains("保留实例"),
        "{s}"
    );

    assert!(
        !d.client().transport().called("TerminateCompShareInstance"),
        "回滚不得删除实例：{:?}",
        d.client().transport().calls()
    );
}

#[test]
fn wait_until_returns_when_target_reached() {
    let mock = MockTransport::sequence(vec![
        INSTANCE_RUNNING.replace("Running", "Starting"),
        INSTANCE_RUNNING.to_string(),
    ]);
    let d = driver(mock);
    let inst = d.wait_until("uhost-1", &[InstanceState::Running]).unwrap();
    assert_eq!(inst.state, InstanceState::Running);
    assert_eq!(d.client().transport().call_count(), 2);
}

#[test]
fn wait_until_errors_when_destroyed() {
    let mock = MockTransport::always(200, INSTANCE_RUNNING.replace("Running", "Unknown"));
    let d = driver(mock);
    // Unknown → Failed，不在目标集内，但也不是 Destroyed → 会超时
    let e = d
        .wait_until("uhost-1", &[InstanceState::Running])
        .unwrap_err();
    assert!(e.to_string().contains("未进入"), "{e}");
}

#[test]
fn invalid_config_rejected_at_construction() {
    // 设计：CompshareDriver::new 不校验 image_id（list 查询不需要），
    // 非法配置在 validate()（创建实例时）被拒绝
    let bad = CompshareConfig {
        image_id: String::new(),
        ..Default::default()
    };
    assert!(
        bad.validate().is_err(),
        "缺 image_id 的配置必须在 validate 被拒绝"
    );
    // 构造本身成功（延迟校验设计）
    let driver = CompshareDriver::new(
        "compshare",
        bad,
        Credential::new("pk", "sk").unwrap(),
        MockTransport::always(200, "{}"),
    );
    assert!(driver.is_ok(), "构造不应校验 image_id（list 查询可用）");
}

#[test]
fn not_found_detection() {
    let e = MnError::Provider {
        provider: "compshare".into(),
        code: "instance_not_found".into(),
        message: "x".into(),
    };
    assert!(is_not_found(&e));
    let e2 = MnError::Provider {
        provider: "compshare".into(),
        code: "1".into(),
        message: "实例 u-1 不存在".into(),
    };
    assert!(is_not_found(&e2));
    assert!(!is_not_found(&MnError::bad_request("x")));
}
// ============================================================
// 实例配置管理接口（改名 / 密码 / 重装 / 升降配 / 计费 / 端口 / 定时关机）
// ============================================================

const OK_ACTION: &str = r#"{"RetCode":0,"UHostId":"uhost-1"}"#;

#[test]
fn rename_sends_name_and_truncates() {
    let v = FakeVendor::new(vec![("ModifyCompShareInstanceName", OK_ACTION.into())]);
    let d = driver(v);
    d.rename("uhost-1", "my-gpu").unwrap();
    let body = d.client().transport().calls().remove(0);
    assert!(
        body.contains("Action=ModifyCompShareInstanceName"),
        "{body}"
    );
    assert!(body.contains("UHostId=uhost-1"), "{body}");
    assert!(body.contains("Name=my-gpu"), "{body}");
}

/// 密码必须 Base64 编码后发送（厂商要求），且不能泄漏明文。
#[test]
fn reset_password_base64_encodes() {
    let v = FakeVendor::new(vec![
        (
            "DescribeCompShareInstance",
            instance_json("uhost-1", "Stopped"),
        ),
        ("ResetCompShareInstancePassword", OK_ACTION.into()),
    ]);
    let d = driver(v);
    d.reset_password("uhost-1", "Abc123!").unwrap();
    let calls = d.client().transport().calls();
    let body = calls
        .iter()
        .find(|c| c.contains("ResetCompShareInstancePassword"))
        .expect("应调用重置密码接口");
    // "Abc123!" 的 Base64 是 "QWJjMTIzIQ=="
    assert!(
        body.contains("Password=QWJjMTIzIQ%3D%3D") || body.contains("Password=QWJjMTIzIQ=="),
        "密码必须是 Base64：{body}"
    );
    // 明文绝不能出现在请求里
    assert!(!body.contains("Abc123"), "明文密码不得出现在请求体：{body}");
}

/// 虚机与容器实例均支持**运行中**重置密码（厂商已放开）。
///
/// 旧实现按实例类型分别校验「虚机必须 Stopped」，与厂商实际能力
/// 脱节（实测优云虚机运行中重置密码完全可用），反而让复用部署的
/// 密码恢复流程被误拒。现已移除状态检查，此测试守护「任意状态
/// 都直接发出重置请求」。
#[test]
fn reset_password_allowed_in_any_state() {
    // 虚机 + Running → 直接重置
    let v = FakeVendor::new(vec![
        (
            "DescribeCompShareInstance",
            instance_json("uhost-1", "Running"),
        ),
        ("ResetCompShareInstancePassword", OK_ACTION.into()),
    ]);
    let d = driver(v);
    d.reset_password("uhost-1", "Abc123!").unwrap();
    assert!(d
        .client()
        .transport()
        .called("ResetCompShareInstancePassword"));

    // 容器 + Running → 同样直接重置
    let container = instance_json("uhost-1", "Running").replace(
        r#""GpuType":"4090","#,
        r#""GpuType":"4090","InstanceType":"Container","#,
    );
    assert!(
        container.contains(r#""InstanceType":"Container""#),
        "测试数据构造失败：{}",
        container
    );
    let v2 = FakeVendor::new(vec![
        ("DescribeCompShareInstance", container),
        ("ResetCompShareInstancePassword", OK_ACTION.into()),
    ]);
    let d2 = driver(v2);
    d2.reset_password("uhost-1", "Abc123!").unwrap();
    assert!(d2
        .client()
        .transport()
        .called("ResetCompShareInstancePassword"));
}

#[test]
fn reinstall_and_resize_require_stopped() {
    let v = FakeVendor::new(vec![(
        "DescribeCompShareInstance",
        instance_json("uhost-1", "Running"),
    )]);
    let d = driver(v);

    for (label, r) in [
        ("重装", d.reinstall("uhost-1", "img-2", None)),
        ("升降配", d.resize_compute("uhost-1", 32, 128, 2)),
        ("磁盘扩容", d.resize_disk("uhost-1", "udisk-1", 500)),
    ] {
        let e = r.expect_err(&format!("{label}在 Running 时必须拒绝"));
        assert!(e.to_string().contains("要求实例已关机"), "{label}: {e}");
    }
    // 三个动作都不得真的发出去
    assert!(!d.client().transport().called("ReinstallCompShareInstance"));
    assert!(!d.client().transport().called("ResizeCompShareInstance"));
}

/// 升降配的内存单位必须是 MB（GB × 1024），错用会差 1024 倍。
#[test]
fn resize_sends_memory_in_mb() {
    let v = FakeVendor::new(vec![
        (
            "DescribeCompShareInstance",
            instance_json("uhost-1", "Stopped"),
        ),
        ("ResizeCompShareInstance", OK_ACTION.into()),
    ]);
    let d = driver(v);
    d.resize_compute("uhost-1", 32, 128, 2).unwrap();
    let body = d
        .client()
        .transport()
        .calls()
        .into_iter()
        .find(|c| c.contains("ResizeCompShareInstance"))
        .unwrap();
    // 128 GB → 131072 MB
    assert!(body.contains("Memory=131072"), "内存必须换算成 MB：{body}");
    assert!(body.contains("Cpu=32"), "{body}");
    assert!(body.contains("Gpu=2"), "{body}");
}

/// 磁盘扩容与计算升降配是**二选一**：不能同时带 CPU 与 DiskId。
#[test]
fn disk_resize_does_not_send_compute_params() {
    let v = FakeVendor::new(vec![
        (
            "DescribeCompShareInstance",
            instance_json("uhost-1", "Stopped"),
        ),
        ("ResizeCompShareInstance", OK_ACTION.into()),
    ]);
    let d = driver(v);
    d.resize_disk("uhost-1", "udisk-1", 500).unwrap();
    let body = d
        .client()
        .transport()
        .calls()
        .into_iter()
        .find(|c| c.contains("ResizeCompShareInstance"))
        .unwrap();
    assert!(body.contains("DiskId=udisk-1"), "{body}");
    assert!(body.contains("DiskSpace=500"), "{body}");
    // 厂商限制：同时传计算参数会被拒
    assert!(!body.contains("Cpu="), "磁盘扩容不得带 CPU：{body}");
    assert!(!body.contains("Memory="), "磁盘扩容不得带 Memory：{body}");
}

#[test]
fn upgrade_price_is_yuan_not_hourly() {
    let v = FakeVendor::new(vec![(
        "GetCompShareInstanceUpgradePrice",
        r#"{"RetCode":0,"Price":356.0,"OriginalPrice":400.0}"#.into(),
    )]);
    let d = driver(v);
    let p = d
        .upgrade_price("uhost-1", Some(32), Some(128), None)
        .unwrap();
    assert!((p.price - 356.0).abs() < 1e-9);
    assert!(!p.is_refund(), "正数是补差价");
    let body = d.client().transport().calls().remove(0);
    // 内存仍是 MB
    assert!(body.contains("Memory=131072"), "{body}");
    // 未传的 GPU 不应出现
    assert!(!body.contains("GPU="), "未指定的参数不得发送：{body}");
}

#[test]
fn refund_price_uses_json_array_and_sums_refundable_only() {
    let v = FakeVendor::new(vec![(
        "GetCompShareRefundPrice",
        r#"{"RetCode":0,"RefundPriceSet":[
                {"UHostId":"u-1","Code":0,"RefundPrice":235.5},
                {"UHostId":"u-2","Code":7,"Message":"不可退","RefundPrice":99.0}
            ]}"#
        .into(),
    )]);
    let d = driver(v);
    let r = d
        .refund_price(&["u-1".to_string(), "u-2".to_string()])
        .unwrap();
    assert_eq!(r.items.len(), 2);
    // 只累加「可退费」的：99 元那条 Code≠0，不能算进去
    assert!((r.total_refundable() - 235.5).abs() < 1e-9);
    assert!(r.find("u-2").map(|i| !i.is_refundable()).unwrap_or(false));

    let body = d.client().transport().calls().remove(0);
    // 必须 JSON 数组，不能是扁平索引键
    assert!(body.contains(r#""UHostIds":["u-1","u-2"]"#), "{body}");
    assert!(!body.contains("UHostIds.0"), "{body}");
}

/// 定时关机：先查 ProjectId 并缓存，第二次不再重复查。
#[test]
fn schedule_stop_fetches_and_caches_project_id() {
    let v = FakeVendor::new(vec![
        (
            "GetProjectList",
            r#"{"RetCode":0,"ProjectSet":[
                    {"ProjectId":"org-a","ProjectName":"A","IsDefault":false},
                    {"ProjectId":"org-b","ProjectName":"B","IsDefault":true}
                ]}"#
            .into(),
        ),
        ("UpdateCompShareStopScheduler", OK_ACTION.into()),
    ]);
    let d = driver(v);

    let at = d.schedule_stop("uhost-1", 3600).unwrap();
    assert!(at > 0);
    // 第二次：不应再查项目
    d.schedule_stop("uhost-1", 3600).unwrap();
    assert_eq!(
        d.client().transport().action_count("GetProjectList"),
        1,
        "项目 ID 必须缓存，不能每次都查"
    );

    let body = d
        .client()
        .transport()
        .calls()
        .into_iter()
        .find(|c| c.contains("UpdateCompShareStopScheduler"))
        .unwrap();
    // 必须用标了 IsDefault 的那个
    assert!(body.contains("ProjectId=org-b"), "{body}");
    assert!(body.contains("SchedulerStopTime="), "{body}");
}

#[test]
fn schedule_stop_rejects_too_soon() {
    let v = FakeVendor::new(vec![]);
    let d = driver(v);
    // 厂商要求 ≥ now + 300 秒
    let e = d.schedule_stop("uhost-1", 60).unwrap_err();
    assert!(e.to_string().contains("300"), "{e}");
    // 提前拦下，不该发出任何请求
    assert_eq!(d.client().transport().calls().len(), 0);
}

/// 端口管理只适用于容器实例。
#[test]
fn update_ports_rejects_vm_instances() {
    let v = FakeVendor::new(vec![(
        "DescribeCompShareInstance",
        instance_json("uhost-1", "Running"),
    )]);
    let d = driver(v);
    let e = d.update_ports("uhost-1", &[8888], &[23]).unwrap_err();
    assert!(e.to_string().contains("仅适用于容器"), "{e}");
    assert!(!d
        .client()
        .transport()
        .called("UpdateCompShareInstancePorts"));
}

/// 带宽切换：顶层 RetCode=0 但单个实例失败，必须能被识别。
#[test]
fn bandwidth_switch_reports_partial_failure() {
    let v = FakeVendor::new(vec![(
        "SwitchCompShareEIPShareBandwidth",
        r#"{"RetCode":0,"request_uuid":"r-1","Results":[
                {"UHostId":"u-1","Success":true,"CurrentScope":"Company"},
                {"UHostId":"u-2","Success":false,"Message":"no eip"}
            ]}"#
        .into(),
    )]);
    let d = driver(v);
    let r = d
        .switch_bandwidth(&["u-1".to_string(), "u-2".to_string()], "Company")
        .unwrap();
    assert_eq!(r.ret_code, 0, "顶层是成功的");
    assert!(!r.all_succeeded(), "但有实例失败，不能算全成功");
    let fails = r.failures();
    assert_eq!(fails.len(), 1);
    assert_eq!(fails[0].0, "u-2");
    assert!(fails[0].1.contains("no eip"));
}

#[test]
fn software_ports_and_url() {
    let v = FakeVendor::new(vec![
        (
            "DescribeCompShareSoftwarePort",
            r#"{"RetCode":0,"SoftwarePort":[
                    {"Software":"JupyterLab","Port":8888},
                    {"Software":"SSH","Port":22}
                ]}"#
            .into(),
        ),
        (
            "GetSoftwareURL",
            r#"{"RetCode":0,"URL":"http://1.2.3.4:8888"}"#.into(),
        ),
    ]);
    let d = driver(v);
    let ports = d.software_ports().unwrap();
    assert_eq!(ports.port_of("ssh"), Some(22), "软件名不区分大小写");
    let url = d.software_url("uhost-1", "JupyterLab").unwrap();
    assert_eq!(url, "http://1.2.3.4:8888");
}

#[test]
fn net_optimizer_per_region() {
    let v = FakeVendor::new(vec![(
        "CheckCompShareNetOptimizer",
        r#"{"RetCode":0,"Optimized":true,"Info":[
                {"Region":"cn-wlcb","Optimized":true},
                {"Region":"cn-sh2","Optimized":false}
            ]}"#
        .into(),
    )]);
    let d = driver(v);
    let r = d.net_optimizer().unwrap();
    assert!(r.optimized_in("cn-wlcb"));
    assert!(!r.optimized_in("cn-sh2"));
    // 未知地域回退到全局值
    assert!(r.optimized_in("cn-unknown"));
}

#[test]
fn create_with_options_requests_expanded_disk() {
    let v = FakeVendor::new(vec![
        ("CheckCompShareResourceCapacity", CAPACITY_OK.to_string()),
        (
            "CreateCompShareInstance",
            r#"{"RetCode":0,"UHostIds":["uhost-bigdisk"]}"#.to_string(),
        ),
        (
            "DescribeCompShareInstance",
            instance_json("uhost-bigdisk", "Running")
                .replace("TotalDiskSpace\":100", "TotalDiskSpace\":139"),
        ),
    ]);
    let d = driver(v);
    let inst = d
        .create_with_options("4090/1x16c/64g", Some("11435"), None, Some(139), None)
        .unwrap();
    assert_eq!(inst.id, "uhost-bigdisk");
    assert_eq!(inst.spec.disk_bytes, 139 * 1024 * 1024 * 1024);
    let body = d
        .client()
        .transport()
        .calls()
        .into_iter()
        .find(|c| c.contains("CreateCompShareInstance"))
        .unwrap();
    assert!(
        body.contains("Size=139"),
        "创建请求必须申请 139G 盘：{body}"
    );
    let cap = d
        .client()
        .transport()
        .calls()
        .into_iter()
        .find(|c| c.contains("CheckCompShareResourceCapacity"))
        .unwrap();
    assert!(
        cap.contains("Size=139"),
        "库存预检口径必须与创建一致：{cap}"
    );
}

#[test]
fn create_with_options_uses_candidate_region_scope() {
    let zones = r#"{"RetCode":0,"ZoneInfo":[
        {"Region":"cn-wlcb","RegionId":1000039,"Zone":"cn-wlcb-01","ZoneId":10027,
         "Describe":"华北二A","IsPod":false,"UnsupportedImageTypes":[]},
        {"Region":"cn-bj2","RegionId":1000040,"Zone":"cn-bj2-03","ZoneId":10030,
         "Describe":"华北一C","IsPod":true,"UnsupportedImageTypes":["System"]},
        {"Region":"cn-bj2","RegionId":1000040,"Zone":"cn-bj2-01","ZoneId":10028,
         "Describe":"华北一B","IsPod":false,"UnsupportedImageTypes":[]}
    ]}"#;
    let v = FakeVendor::new(vec![
        ("DescribeCompShareSupportZone", zones.to_string()),
        (
            "CheckCompShareResourceCapacity",
            r#"{"RetCode":0,"Specs":[{"Gpu":1,"Cpu":14,"Mem":32,"ResourceEnough":true}]}"#
                .to_string(),
        ),
        (
            "CreateCompShareInstance",
            r#"{"RetCode":0,"UHostIds":["uhost-bj2"]}"#.to_string(),
        ),
        (
            "DescribeCompShareInstance",
            instance_json("uhost-bj2", "Running"),
        ),
    ]);
    let d = driver(v);
    let inst = d
        .create_with_options("4090/1x14c/32g", Some("11435"), None, None, Some("cn-bj2"))
        .unwrap();
    assert_eq!(inst.id, "uhost-bj2");
    let calls = d.client().transport().calls();
    let create = calls
        .iter()
        .find(|c| c.contains("CreateCompShareInstance"))
        .unwrap();
    let cap = calls
        .iter()
        .find(|c| c.contains("CheckCompShareResourceCapacity"))
        .unwrap();
    assert!(
        create.contains("Region=cn-bj2"),
        "创建请求必须打到候选规格所在地域：{create}"
    );
    assert!(
        cap.contains("Region=cn-bj2"),
        "库存预检必须与创建同地域：{cap}"
    );
    assert!(
        create.contains("Zone=cn-bj2-01"),
        "必须优先选支持系统镜像的虚机可用区，而非容器区 cn-bj2-03：{create}"
    );
}
