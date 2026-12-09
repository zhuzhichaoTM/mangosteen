use super::*;
use crate::compshare::model::CapacityResponse;
use crate::compshare::transport::HttpResponse;
use crate::compshare::Credential;
use std::sync::Mutex;

fn cred() -> Credential {
    Credential::new("pk", "sk").unwrap()
}

// ---------------------------------------------------------- 纯逻辑

fn spec(gpu: u32, cpu: u32, mem: u64, ok: bool) -> CapacitySpec {
    CapacitySpec {
        gpu,
        cpu,
        mem_gb: mem,
        resource_enough: ok,
    }
}

fn entry(gpu_type: &str, region: &str, zone: &str, specs: Vec<CapacitySpec>) -> ZoneGpuCapacity {
    ZoneGpuCapacity {
        region: region.into(),
        zone: zone.into(),
        zone_name: zone.into(),
        gpu_type: gpu_type.into(),
        specs,
        error: None,
    }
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
fn has_any_and_extremes() {
    let e = entry(
        "4090",
        "cn-wlcb",
        "cn-wlcb-01",
        vec![
            spec(1, 16, 32, true),
            spec(1, 16, 64, true),
            spec(2, 32, 128, false),
        ],
    );
    assert!(e.has_any());
    assert_eq!(e.available_specs().len(), 2);
    assert_eq!(e.smallest_available().map(|s| s.mem_gb), Some(32));
    assert_eq!(e.largest_available().map(|s| s.mem_gb), Some(64));

    // 全部不足
    let out = entry("4090", "cn", "z", vec![spec(1, 16, 64, false)]);
    assert!(!out.has_any());
    assert!(out.smallest_available().is_none());
}

#[test]
fn matrix_aggregates_by_type_and_region() {
    let mut m = CapacityMatrix::default();
    m.entries.push(entry(
        "4090",
        "cn-wlcb",
        "cn-wlcb-01",
        vec![spec(1, 16, 64, true)],
    ));
    m.entries.push(entry(
        "4090",
        "cn-sh2",
        "cn-sh2-02",
        vec![spec(1, 16, 64, true)],
    ));
    m.entries.push(entry(
        "5090",
        "cn-wlcb",
        "cn-wlcb-01",
        vec![spec(1, 16, 96, false)],
    ));
    m.entries.push(ZoneGpuCapacity {
        region: "cn-bj2".into(),
        zone: "cn-bj2-03".into(),
        zone_name: "华北一C".into(),
        gpu_type: "A100".into(),
        specs: vec![],
        error: Some("boom".into()),
    });

    assert_eq!(m.in_stock_count(), 2);
    assert_eq!(m.failed_count(), 1);

    let by_type = m.by_gpu_type();
    assert_eq!(by_type.get("4090").map(|v| v.len()), Some(2));
    // 5090 全部缺货，不应出现
    assert!(!by_type.contains_key("5090"));
    assert!(!by_type.contains_key("A100"), "失败条目不算有货");

    let by_region = m.by_region();
    assert_eq!(by_region.get("cn-wlcb").map(|v| v.len()), Some(1));
    assert_eq!(by_region.get("cn-sh2").map(|v| v.len()), Some(1));

    assert!(m.is_anywhere_in_stock("4090"));
    assert!(!m.is_anywhere_in_stock("5090"));
    assert!(m.is_anywhere_in_stock(" 4090 "));
}

#[test]
fn out_of_stock_types_excludes_failures_and_stocked() {
    let mut m = CapacityMatrix::default();
    // 4090 查询成功但全平台无货 → 属于「缺货」
    m.entries.push(entry(
        "4090",
        "cn-wlcb",
        "cn-wlcb-01",
        vec![spec(1, 16, 64, false)],
    ));
    m.entries.push(entry(
        "4090",
        "cn-sh2",
        "cn-sh2-02",
        vec![spec(1, 16, 64, false)],
    ));
    // 5090 有货 → 不属于缺货
    m.entries.push(entry(
        "5090",
        "cn-wlcb",
        "cn-wlcb-01",
        vec![spec(1, 16, 96, true)],
    ));
    // A100 查询失败 → 不属于缺货（是「不知道」）
    m.entries.push(ZoneGpuCapacity {
        region: "cn-x".into(),
        zone: "cn-x-01".into(),
        zone_name: "X".into(),
        gpu_type: "A100".into(),
        specs: vec![],
        error: Some("boom".into()),
    });

    let out = m.out_of_stock_types();
    assert_eq!(out, vec!["4090"]);
    // 失败不能被误报成缺货
    assert!(!out.contains(&"A100".to_string()));
    assert!(!out.contains(&"5090".to_string()));
}

#[test]
fn out_of_stock_drops_type_stocked_elsewhere() {
    // 同一卡型：一个区缺货、另一个区有货 → 不算全平台缺货
    let mut m = CapacityMatrix::default();
    m.entries.push(entry(
        "4090",
        "cn-a",
        "cn-a-01",
        vec![spec(1, 16, 64, false)],
    ));
    m.entries.push(entry(
        "4090",
        "cn-b",
        "cn-b-01",
        vec![spec(1, 16, 64, true)],
    ));
    assert!(m.out_of_stock_types().is_empty());
    assert!(m.is_anywhere_in_stock("4090"));
}

#[test]
fn recommend_prefers_consumer_cards() {
    let mut m = CapacityMatrix::default();
    // A100 有货但偏好靠后
    m.entries.push(entry(
        "A100",
        "cn-wlcb",
        "cn-wlcb-01",
        vec![spec(1, 16, 64, true)],
    ));
    // 4090 有货且优先
    m.entries.push(entry(
        "4090",
        "cn-sh2",
        "cn-sh2-02",
        vec![spec(1, 16, 64, true)],
    ));
    let best = m.recommend().unwrap();
    assert_eq!(best.gpu_type, "4090");
    assert_eq!(best.region, "cn-sh2");
}

#[test]
fn recommend_none_when_nothing_in_stock() {
    let mut m = CapacityMatrix::default();
    m.entries
        .push(entry("4090", "cn", "z", vec![spec(1, 16, 64, false)]));
    assert!(m.recommend().is_none());
}

#[test]
fn gpu_allowlist_matching() {
    let mut o = ScanOptions::default();
    assert!(o.allows("4090"), "空白名单不限制");
    o.gpu_allowlist = vec!["4090".into(), "5090".into()];
    assert!(o.allows("4090"));
    assert!(o.allows(" 5090 "));
    assert!(!o.allows("A100"));
}

// ---------------------------------------------------------- 扫描行为

/// 按 Action + GpuType 路由的假厂商。
///
/// 可用区库存接口对同一可用区的不同卡型返回不同结果，因此路由键
/// 必须是 (Action, GpuType)，而不是只有 Action。
struct ZoneVendor {
    zones: String,
    /// (zone, gpu_type) -> Specs JSON 片段
    capacity: Mutex<BTreeMap<(String, String), String>>,
    /// zone -> AvailableInstanceTypes JSON 片段
    types: Mutex<BTreeMap<String, String>>,
    calls: Mutex<Vec<String>>,
}

impl ZoneVendor {
    fn new(zones: &str) -> Self {
        Self {
            zones: zones.to_string(),
            capacity: Mutex::new(BTreeMap::new()),
            types: Mutex::new(BTreeMap::new()),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn with_type(self, zone: &str, types_json: &str) -> Self {
        self.types
            .lock()
            .unwrap()
            .insert(zone.to_string(), types_json.to_string());
        self
    }

    fn with_capacity(self, zone: &str, gpu: &str, specs_json: &str) -> Self {
        self.capacity
            .lock()
            .unwrap()
            .insert((zone.to_string(), gpu.to_string()), specs_json.to_string());
        self
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().map(|v| v.clone()).unwrap_or_default()
    }

    fn capacity_call_count(&self) -> usize {
        self.calls()
            .iter()
            .filter(|c| c.contains("Action=CheckCompShareResourceCapacity"))
            .count()
    }
}

impl Transport for ZoneVendor {
    fn execute(&self, req: &crate::compshare::transport::HttpRequest) -> MnResult<HttpResponse> {
        let body = req.body.clone().unwrap_or_default();
        self.calls.lock().unwrap().push(body.clone());
        let get = |k: &str| {
            body.split('&')
                .find_map(|kv| kv.strip_prefix(&format!("{k}=")))
                .unwrap_or("")
                .replace("%2F", "/")
                .replace("%3A", ":")
        };
        let action = get("Action");
        let zone = get("Zone");
        let gpu = get("GpuType");

        let resp = match action.as_str() {
            "DescribeCompShareSupportZone" => self.zones.clone(),
            "DescribeAvailableCompShareInstanceTypes" => {
                let t = self.types.lock().unwrap();
                format!(
                    r#"{{"RetCode":0,"AvailableInstanceTypes":{}}}"#,
                    t.get(&zone).map(|s| s.as_str()).unwrap_or("[]")
                )
            }
            "CheckCompShareResourceCapacity" => {
                let c = self.capacity.lock().unwrap();
                match c.get(&(zone, gpu)) {
                    Some(specs) => {
                        format!(r#"{{"RetCode":0,"Specs":{specs}}}"#)
                    }
                    // 未注册的 (zone, gpu) 视为接口报错，用于测试容错
                    None => r#"{"RetCode":8433,"Message":"service error"}"#.to_string(),
                }
            }
            _ => r#"{"RetCode":1,"Message":"unrouted"}"#.to_string(),
        };
        Ok(HttpResponse::new(200, resp))
    }
}

const ZONES_TWO_VM: &str = r#"{"RetCode":0,"ZoneInfo":[
        {"Region":"cn-wlcb","Zone":"cn-wlcb-01","Describe":"华北二A","IsPod":false,"UnsupportedImageTypes":[]},
        {"Region":"cn-sh2","Zone":"cn-sh2-02","Describe":"上海二B","IsPod":false,"UnsupportedImageTypes":[]},
        {"Region":"cn-bj2","Zone":"cn-bj2-03","Describe":"华北一C","IsPod":true,"UnsupportedImageTypes":["System"]}
    ]}"#;

fn types_4090() -> &'static str {
    r#"[{"Name":"4090","Status":"Normal","GraphicsMemory":{"Value":24,"Rate":3}}]"#
}

fn client(vendor: ZoneVendor) -> CompshareClient<ZoneVendor> {
    CompshareClient::new(crate::compshare::DEFAULT_ENDPOINT, cred(), vendor, "", "").unwrap()
}

#[test]
fn scan_skips_container_zones_and_probes_vm_zones() {
    let vendor = ZoneVendor::new(ZONES_TWO_VM)
        .with_type("cn-wlcb-01", types_4090())
        .with_type("cn-sh2-02", types_4090())
        .with_capacity(
            "cn-wlcb-01",
            "4090",
            r#"[{"Gpu":1,"Cpu":16,"Mem":64,"ResourceEnough":true}]"#,
        )
        .with_capacity(
            "cn-sh2-02",
            "4090",
            r#"[{"Gpu":1,"Cpu":16,"Mem":64,"ResourceEnough":false}]"#,
        );
    let c = client(vendor);
    let m = scan_all(&c, "img-1", &ScanOptions::default()).unwrap();

    // 容器可用区被跳过并记录原因
    assert!(m
        .skipped
        .iter()
        .any(|s| s.contains("cn-bj2-03") && s.contains("容器")));
    // 两个虚机可用区各一条
    assert_eq!(m.entries.len(), 2);
    assert_eq!(m.in_stock_count(), 1);
    let best = m.recommend().unwrap();
    assert_eq!(best.zone, "cn-wlcb-01");
}

#[test]
fn scan_tolerates_single_point_failure() {
    // cn-sh2-02 的库存查询未注册 → 该点报错，但不影响 cn-wlcb-01
    let vendor = ZoneVendor::new(ZONES_TWO_VM)
        .with_type("cn-wlcb-01", types_4090())
        .with_type("cn-sh2-02", types_4090())
        .with_capacity(
            "cn-wlcb-01",
            "4090",
            r#"[{"Gpu":1,"Cpu":16,"Mem":64,"ResourceEnough":true}]"#,
        );
    let c = client(vendor);
    let m = scan_all(&c, "img-1", &ScanOptions::default()).unwrap();

    assert_eq!(m.entries.len(), 2);
    assert_eq!(m.failed_count(), 1);
    assert!(m.is_anywhere_in_stock("4090"));
    assert_eq!(m.recommend().unwrap().zone, "cn-wlcb-01");
}

#[test]
fn scan_queries_only_allowlisted_gpu_types() {
    let two_types = r#"[
            {"Name":"4090","Status":"Normal","GraphicsMemory":{"Value":24,"Rate":3}},
            {"Name":"A100","Status":"Normal","GraphicsMemory":{"Value":80,"Rate":5}}
        ]"#;
    let vendor = ZoneVendor::new(ZONES_TWO_VM)
        .with_type("cn-wlcb-01", two_types)
        .with_type("cn-sh2-02", two_types)
        .with_capacity(
            "cn-wlcb-01",
            "4090",
            r#"[{"Gpu":1,"Cpu":16,"Mem":64,"ResourceEnough":true}]"#,
        );
    let c = client(vendor);
    let opts = ScanOptions {
        gpu_allowlist: vec!["4090".into()],
        ..Default::default()
    };
    let m = scan_all(&c, "img-1", &opts).unwrap();
    // A100 被白名单排除，不应发起库存查询
    assert!(m.entries.iter().all(|e| e.gpu_type == "4090"));
    assert_eq!(m.entries.len(), 2);
}

#[test]
fn scan_sends_expected_params() {
    let vendor = ZoneVendor::new(ZONES_TWO_VM)
        .with_type("cn-wlcb-01", types_4090())
        .with_type("cn-sh2-02", types_4090())
        .with_capacity(
            "cn-wlcb-01",
            "4090",
            r#"[{"Gpu":1,"Cpu":16,"Mem":64,"ResourceEnough":true}]"#,
        )
        .with_capacity("cn-sh2-02", "4090", r#"[]"#);
    let c = client(vendor);
    let opts = ScanOptions {
        charge_type: "Spot".into(),
        disk_size_gb: 60,
        ..Default::default()
    };
    scan_all(&c, "img-9", &opts).unwrap();

    let calls = c.transport().calls();
    let cap: Vec<&String> = calls
        .iter()
        .filter(|c| c.contains("Action=CheckCompShareResourceCapacity"))
        .collect();
    assert!(!cap.is_empty());
    let body = cap[0];
    // 必填参数齐全
    assert!(body.contains("GpuType=4090"), "{body}");
    assert!(body.contains("MachineType=G"), "{body}");
    assert!(body.contains("MinimalCpuPlatform=Auto"), "{body}");
    assert!(body.contains("CompShareImageId=img-9"), "{body}");
    assert!(body.contains("ChargeType=Spot"), "{body}");
    // 磁盘扁平化
    assert!(body.contains("Disks.0.IsBoot=true"), "{body}");
    assert!(body.contains("Disks.0.Size=60"), "{body}");
    // Region/Zone 是必填参数，必须真的出现在请求里
    assert!(body.contains("Region="), "库存查询必须带 Region：{body}");
    assert!(body.contains("Zone="), "库存查询必须带 Zone：{body}");
    assert!(
        body.contains("Zone=cn-wlcb-01") || body.contains("Zone=cn-sh2-02"),
        "{body}"
    );
    // 每个可用区的请求应带自己的 Zone，不能张冠李戴
    for call in cap {
        let zone_ok = (call.contains("Zone=cn-wlcb-01") && call.contains("Region=cn-wlcb"))
            || (call.contains("Zone=cn-sh2-02") && call.contains("Region=cn-sh2"));
        assert!(zone_ok, "Region 与 Zone 必须成对且匹配：{call}");
    }
}

#[test]
fn scan_reports_zone_without_system_image_support() {
    // 虚机但列了不支持 System（异常配置）也应跳过
    let zones = r#"{"RetCode":0,"ZoneInfo":[
            {"Region":"cn-x","Zone":"cn-x-01","Describe":"X","IsPod":false,
             "UnsupportedImageTypes":["System"]}
        ]}"#;
    let c = client(ZoneVendor::new(zones));
    let m = scan_all(&c, "img-1", &ScanOptions::default()).unwrap();
    assert!(m.entries.is_empty());
    assert!(m.skipped.iter().any(|s| s.contains("不支持系统镜像")));
}

#[test]
fn scan_with_no_zones_is_empty_not_error() {
    let c = client(ZoneVendor::new(r#"{"RetCode":0,"ZoneInfo":[]}"#));
    let m = scan_all(&c, "img-1", &ScanOptions::default()).unwrap();
    assert!(m.entries.is_empty());
    assert_eq!(m.in_stock_count(), 0);
    assert!(m.recommend().is_none());
    // 不应发出任何库存请求
    assert_eq!(c.transport().capacity_call_count(), 0);
}

#[test]
fn capacity_response_parsing_is_shared() {
    // 保证扫描用的是与驱动同一套解析（Specs 的 Mem 是 GB）
    let r: CapacityResponse = serde_json::from_str(
        r#"{"RetCode":0,"Specs":[{"Gpu":1,"Cpu":16,"Mem":32,"ResourceEnough":true}]}"#,
    )
    .unwrap();
    assert_eq!(r.specs[0].mem_gb, 32);
    assert!(r.is_enough(1, 16, 32));
}

#[test]
fn quotable_specs_only_include_in_stock_and_are_sorted() {
    let mut m = CapacityMatrix::default();
    m.entries.push(entry(
        "4090",
        "cn-wlcb",
        "cn-wlcb-01",
        vec![
            // 故意乱序，验证会按规模排序
            spec(2, 32, 128, true),
            spec(1, 16, 64, true),
            // 缺货的不应出现
            spec(1, 16, 32, false),
        ],
    ));
    // 失败条目不参与
    m.entries.push(ZoneGpuCapacity {
        region: "cn-x".into(),
        zone: "cn-x-01".into(),
        zone_name: "X".into(),
        gpu_type: "A100".into(),
        specs: vec![],
        error: Some("boom".into()),
    });

    let q = m.quotable_specs();
    assert_eq!(q.len(), 2);
    assert_eq!((q[0].gpu, q[0].cpu, q[0].mem_gb), (1, 16, 64));
    assert_eq!((q[1].gpu, q[1].cpu, q[1].mem_gb), (2, 32, 128));
    assert_eq!(q[0].spec_id(), "4090/1x16c/64g");
    // 价格接口要求 MB
    assert_eq!(q[0].memory_mb(), 65536);
}

#[test]
fn price_board_ordering_and_helpers() {
    let spec_a = QuotableSpec {
        region: "cn".into(),
        zone: "z1".into(),
        zone_name: "Z1".into(),
        gpu_type: "A100".into(),
        gpu: 1,
        cpu: 16,
        mem_gb: 64,
    };
    let spec_b = QuotableSpec {
        gpu_type: "4090".into(),
        ..spec_a.clone()
    };
    let spec_c = QuotableSpec {
        gpu_type: "MonthOnly".into(),
        ..spec_a.clone()
    };
    let board = PriceBoard {
        options: vec![
            PricedOption {
                spec: spec_b,
                per_hour_cny: 1.5,
                raw_amount_cny: 1.5,
                charge_type: "Postpay".into(),
                breakdown: String::new(),
            },
            PricedOption {
                spec: spec_a,
                per_hour_cny: 9.0,
                raw_amount_cny: 9.0,
                charge_type: "Postpay".into(),
                breakdown: String::new(),
            },
            PricedOption {
                spec: spec_c,
                per_hour_cny: 0.5,
                raw_amount_cny: 360.0,
                charge_type: "Month".into(),
                breakdown: String::new(),
            },
        ],
        failed: vec![],
    };

    // 裸价格最低是 MonthOnly（0.5/h），但它按月计费不可随时释放
    assert_eq!(board.cheapest().map(|o| o.per_hour_cny), Some(0.5));
    // 只看「可随时释放」时应跳过月付，选 4090（1.5/h）
    let rel = board.cheapest_releasable().unwrap();
    assert_eq!(rel.spec.gpu_type, "4090");
    assert!((rel.per_hour_cny - 1.5).abs() < 1e-9);

    // 每 GiB 显存成本（闭包按卡型给显存）：
    //   MonthOnly 0.5/24 = 0.0208
    //   4090      1.5/24 = 0.0625
    //   A100      9.0/80 = 0.1125
    // 排序应严格按该比值升序。
    let by_eff = board.sorted_by_vram_efficiency(|t| match t {
        "4090" => 24,
        "A100" => 80,
        _ => 24,
    });
    let order: Vec<&str> = by_eff.iter().map(|o| o.spec.gpu_type.as_str()).collect();
    assert_eq!(order, vec!["MonthOnly", "4090", "A100"]);
    // 裸价格最便宜的是 MonthOnly，但若只看「可随时释放」则是 4090
    assert_eq!(board.cheapest().unwrap().spec.gpu_type, "MonthOnly");
    assert_eq!(board.cheapest_releasable().unwrap().spec.gpu_type, "4090");
}

// ---------------------------------------------------------- 真实查价

/// 按 (Action, Zone, GpuType) 路由的假厂商，用于查价测试。
struct PriceVendor {
    zone: String,
    /// gpu_type -> PriceDetails JSON 片段
    prices: Mutex<BTreeMap<String, String>>,
    calls: Mutex<Vec<String>>,
}

impl PriceVendor {
    fn new(zone: &str) -> Self {
        Self {
            zone: zone.to_string(),
            prices: Mutex::new(BTreeMap::new()),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn with_price(self, gpu: &str, details: &str) -> Self {
        self.prices
            .lock()
            .unwrap()
            .insert(gpu.to_string(), details.to_string());
        self
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().map(|v| v.clone()).unwrap_or_default()
    }
}

impl Transport for PriceVendor {
    fn execute(&self, req: &crate::compshare::transport::HttpRequest) -> MnResult<HttpResponse> {
        let body = req.body.clone().unwrap_or_default();
        self.calls.lock().unwrap().push(body.clone());
        let get = |k: &str| {
            body.split('&')
                .find_map(|kv| kv.strip_prefix(&format!("{k}=")))
                .unwrap_or("")
                .to_string()
        };
        let action = get("Action");
        let gpu = get("GpuType");
        let zone = get("Zone");
        let resp = match action.as_str() {
            "GetCompShareInstancePrice" => {
                // Zone 必须与客户端绑定的可用区一致，否则视为参数错
                if zone != self.zone {
                    r#"{"RetCode":230,"Message":"Params [Zone] not available"}"#.to_string()
                } else {
                    let p = self.prices.lock().unwrap();
                    match p.get(&gpu) {
                        Some(d) => format!(r#"{{"RetCode":0,"PriceDetails":{d}}}"#),
                        None => r#"{"RetCode":8433,"Message":"service error"}"#.to_string(),
                    }
                }
            }
            _ => r#"{"RetCode":1,"Message":"unrouted"}"#.to_string(),
        };
        Ok(HttpResponse::new(200, resp))
    }
}

fn priced_spec(gpu: &str, mem: u64) -> QuotableSpec {
    QuotableSpec {
        region: "cn-wlcb".into(),
        zone: "cn-wlcb-01".into(),
        zone_name: "华北二A".into(),
        gpu_type: gpu.into(),
        gpu: 1,
        cpu: 16,
        mem_gb: mem,
    }
}

#[test]
fn price_quotes_sorts_cheapest_first() {
    let vendor = PriceVendor::new("cn-wlcb-01")
        .with_price(
            "A100",
            r#"[{"ChargeType":"Postpay","Instance":9.0,"SystemDisks":0.0}]"#,
        )
        .with_price(
            "5090",
            r#"[{"ChargeType":"Postpay","Instance":1.5,"SystemDisks":0.0}]"#,
        );
    let c =
        CompshareClient::new(crate::compshare::DEFAULT_ENDPOINT, cred(), vendor, "", "").unwrap();
    let board = price_quotes(
        &c,
        &[priced_spec("A100", 64), priced_spec("5090", 96)],
        "Postpay",
        "CLOUD_SSD",
        100,
    );
    assert_eq!(board.options.len(), 2);
    assert_eq!(
        board.cheapest().map(|o| o.spec.gpu_type.as_str()),
        Some("5090")
    );
    assert!((board.cheapest().unwrap().per_hour_cny - 1.5).abs() < 1e-9);
}

#[test]
fn price_quotes_converts_monthly() {
    // 月价 720 → 1.0 元/小时
    let vendor = PriceVendor::new("cn-wlcb-01")
        .with_price("4090", r#"[{"ChargeType":"Month","Instance":720.0}]"#);
    let c =
        CompshareClient::new(crate::compshare::DEFAULT_ENDPOINT, cred(), vendor, "", "").unwrap();
    let board = price_quotes(&c, &[priced_spec("4090", 64)], "Month", "CLOUD_SSD", 100);
    let opt = board.cheapest().unwrap();
    assert!(
        (opt.per_hour_cny - 1.0).abs() < 1e-9,
        "got {}",
        opt.per_hour_cny
    );
    assert_float_eq(opt.raw_amount_cny, 720.0);
}

#[test]
fn price_quotes_tolerates_partial_failure() {
    // A100 未注册价格 → 失败，但不影响 5090
    let vendor = PriceVendor::new("cn-wlcb-01")
        .with_price("5090", r#"[{"ChargeType":"Postpay","Instance":2.0}]"#);
    let c =
        CompshareClient::new(crate::compshare::DEFAULT_ENDPOINT, cred(), vendor, "", "").unwrap();
    let board = price_quotes(
        &c,
        &[priced_spec("A100", 64), priced_spec("5090", 96)],
        "Postpay",
        "CLOUD_SSD",
        100,
    );
    assert_eq!(board.options.len(), 1);
    assert_eq!(board.failed.len(), 1);
    assert_eq!(board.failed[0].0.gpu_type, "A100");
    assert_eq!(board.cheapest().unwrap().spec.gpu_type, "5090");
}

#[test]
fn price_quotes_sends_region_zone_and_memory_in_mb() {
    let vendor = PriceVendor::new("cn-wlcb-01")
        .with_price("5090", r#"[{"ChargeType":"Postpay","Instance":2.0}]"#);
    let c =
        CompshareClient::new(crate::compshare::DEFAULT_ENDPOINT, cred(), vendor, "", "").unwrap();
    price_quotes(&c, &[priced_spec("5090", 96)], "Postpay", "CLOUD_SSD", 100);
    let calls = c.transport().calls();
    let body = &calls[0];
    assert!(body.contains("Action=GetCompShareInstancePrice"), "{body}");
    // Region/Zone 是定位参数，必须带
    assert!(body.contains("Region=cn-wlcb"), "{body}");
    assert!(body.contains("Zone=cn-wlcb-01"), "{body}");
    // Memory 必须是 MB
    assert!(body.contains("Memory=98304"), "96GB 应为 98304MB：{body}");
    assert!(body.contains("Gpu=1"), "{body}");
    assert!(body.contains("Cpu=16"), "{body}");
    assert!(body.contains("ChargeType=Postpay"), "{body}");
}

#[test]
fn price_quotes_all_failed_returns_empty_board() {
    let vendor = PriceVendor::new("cn-wlcb-01");
    let c =
        CompshareClient::new(crate::compshare::DEFAULT_ENDPOINT, cred(), vendor, "", "").unwrap();
    let board = price_quotes(&c, &[priced_spec("4090", 64)], "Postpay", "CLOUD_SSD", 100);
    assert!(board.options.is_empty());
    assert_eq!(board.failed.len(), 1);
    assert!(board.cheapest().is_none());
}

// ---------------------------------------------------------- 下单前复核

/// 按 (Action, Zone, GpuType) 返回固定库存结果的假厂商。
struct StockVendor {
    zone: String,
    /// `Specs` 数组 JSON
    specs: String,
    /// 是否让接口报错
    broken: bool,
}

impl Transport for StockVendor {
    fn execute(&self, req: &crate::compshare::transport::HttpRequest) -> MnResult<HttpResponse> {
        let body = req.body.clone().unwrap_or_default();
        if self.broken {
            return Ok(HttpResponse::new(
                200,
                r#"{"RetCode":8433,"Message":"service error"}"#,
            ));
        }
        let get = |k: &str| {
            body.split('&')
                .find_map(|kv| kv.strip_prefix(&format!("{k}=")))
                .unwrap_or("")
                .to_string()
        };
        if get("Zone") != self.zone {
            return Ok(HttpResponse::new(
                200,
                r#"{"RetCode":230,"Message":"Params [Zone] not available"}"#,
            ));
        }
        Ok(HttpResponse::new(
            200,
            format!(r#"{{"RetCode":0,"Specs":{}}}"#, self.specs),
        ))
    }
}

fn stock_client(specs: &str, broken: bool) -> CompshareClient<StockVendor> {
    CompshareClient::new(
        crate::compshare::DEFAULT_ENDPOINT,
        cred(),
        StockVendor {
            zone: "cn-wlcb-01".into(),
            specs: specs.to_string(),
            broken,
        },
        "",
        "",
    )
    .unwrap()
}

#[test]
fn precheck_detects_available() {
    let c = stock_client(
        r#"[{"Gpu":1,"Cpu":16,"Mem":64,"ResourceEnough":true}]"#,
        false,
    );
    assert_eq!(
        precheck_stock(&c, &priced_spec("5090", 64), &ScanOptions::default(), "img"),
        PrecheckResult::Available
    );
}

#[test]
fn precheck_detects_sold_out() {
    // 快照说有货，复核时已售罄 —— 这正是需要复核的原因
    let c = stock_client(
        r#"[{"Gpu":1,"Cpu":16,"Mem":64,"ResourceEnough":false}]"#,
        false,
    );
    assert_eq!(
        precheck_stock(&c, &priced_spec("5090", 64), &ScanOptions::default(), "img"),
        PrecheckResult::SoldOut
    );
}

#[test]
fn precheck_sold_out_when_combo_missing() {
    // 未出现在结果里的组合视为售罄（保守）
    let c = stock_client(
        r#"[{"Gpu":2,"Cpu":32,"Mem":128,"ResourceEnough":true}]"#,
        false,
    );
    assert_eq!(
        precheck_stock(&c, &priced_spec("5090", 64), &ScanOptions::default(), "img"),
        PrecheckResult::SoldOut
    );
}

#[test]
fn precheck_unknown_on_interface_failure() {
    // 查不到 ≠ 没有。接口失败时应返回 Unknown，让调用方仍去尝试，
    // 否则可能错过唯一可用的机器。
    let c = stock_client("[]", true);
    assert_eq!(
        precheck_stock(&c, &priced_spec("5090", 64), &ScanOptions::default(), "img"),
        PrecheckResult::Unknown
    );
}

#[test]
fn precheck_unknown_on_zone_mismatch() {
    // 客户端 zone 与 spec zone 不一致 → 厂商报参数错 → Unknown
    let c = stock_client(
        r#"[{"Gpu":1,"Cpu":16,"Mem":64,"ResourceEnough":true}]"#,
        false,
    );
    let mut spec = priced_spec("5090", 64);
    spec.zone = "cn-sh2-02".into();
    assert_eq!(
        precheck_stock(&c, &spec, &ScanOptions::default(), "img"),
        PrecheckResult::Unknown
    );
}
