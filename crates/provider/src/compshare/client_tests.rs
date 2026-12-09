use super::*;
use crate::compshare::transport::MockTransport;

fn cred() -> Credential {
    Credential::new("test-public-key", "test-private-key").unwrap()
}

fn client(mock: MockTransport) -> CompshareClient<MockTransport> {
    CompshareClient::new(DEFAULT_ENDPOINT, cred(), mock, "cn-wlcb", "cn-wlcb-01").unwrap()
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
fn rejects_insecure_endpoint() {
    let e = CompshareClient::new(
        "http://api.compshare.cn",
        cred(),
        MockTransport::always(200, "{}"),
        "cn-wlcb",
        "cn-wlcb-01",
    )
    .unwrap_err();
    assert!(e.to_string().contains("https"), "{e}");
}

#[test]
fn empty_region_means_do_not_inject() {
    // Region 是可选参数：空表示「查全部地域」，不能因此报错，
    // 也不能把空串/占位值塞进请求（厂商会回 Params [Region] not available）
    let c = CompshareClient::new(
        DEFAULT_ENDPOINT,
        cred(),
        MockTransport::always(200, r#"{"RetCode":0,"ZoneInfo":[]}"#),
        "",
        "",
    )
    .unwrap();
    assert!(!c.has_region());
    c.zones().unwrap();
    let body = c.transport().requests()[0].body.clone().unwrap();
    assert!(!body.contains("Region="), "不应注入空 Region：{body}");
    assert!(!body.contains("Zone="), "不应注入空 Zone：{body}");
}

#[test]
fn region_is_trimmed() {
    let c = CompshareClient::new(
        DEFAULT_ENDPOINT,
        cred(),
        MockTransport::always(200, r#"{"RetCode":0,"ZoneInfo":[]}"#),
        "  cn-wlcb  ",
        "  ",
    )
    .unwrap();
    assert_eq!(c.scope_label(), "cn-wlcb");
    assert!(!c.has_zone());
}

#[test]
fn scope_label_reflects_config() {
    let c = client(MockTransport::always(200, "{}"));
    assert_eq!(c.scope_label(), "cn-wlcb/cn-wlcb-01");
}

#[test]
fn zones_filter_sends_region_when_given() {
    let mock = MockTransport::always(200, r#"{"RetCode":0,"ZoneInfo":[]}"#);
    let c = client(mock);
    c.zones_filtered(Some("cn-sh2")).unwrap();
    let body = c.transport().requests()[0].body.clone().unwrap();
    assert!(
        body.contains("Action=DescribeCompShareSupportZone"),
        "{body}"
    );
    assert!(body.contains("Region=cn-sh2"), "{body}");
    // 本接口不接受 Zone：不能把客户端配置的 zone 塞进去
    assert!(!body.contains("Zone="), "{body}");
}

#[test]
fn zones_filter_ignores_blank_region() {
    let mock = MockTransport::always(200, r#"{"RetCode":0,"ZoneInfo":[]}"#);
    let c = client(mock);
    c.zones_filtered(Some("   ")).unwrap();
    let body = c.transport().requests()[0].body.clone().unwrap();
    // 空白等于不筛选 → 不注入 Region（否则厂商会判非法参数）
    assert!(!body.contains("Region="), "{body}");
}

#[test]
fn zones_uses_client_region_as_default_filter() {
    let mock = MockTransport::always(200, r#"{"RetCode":0,"ZoneInfo":[]}"#);
    let c = client(mock); // 客户端 region = cn-wlcb
    c.zones().unwrap();
    let body = c.transport().requests()[0].body.clone().unwrap();
    assert!(body.contains("Region=cn-wlcb"), "{body}");
}

const ZONES_DOC: &str = r#"{"RetCode":0,"request_uuid":"u-1","ZoneInfo":[
        {"Region":"cn-wlcb","RegionId":1000039,"Zone":"cn-wlcb-01","ZoneId":10027,"Describe":"华北二A","IsPod":false},
        {"Region":"cn-sh2","RegionId":1000009,"Zone":"cn-sh2-02","ZoneId":8200,"Describe":"上海二B","IsPod":false},
        {"Region":"cn-bj2","RegionId":1000001,"Zone":"cn-bj2-03","ZoneId":5001,"Describe":"华北一C","IsPod":true}
    ]}"#;

#[test]
fn pick_zone_prefers_vm_zone() {
    let c = client(MockTransport::always(200, ZONES_DOC));
    let z = c.pick_zone("cn-wlcb").unwrap().expect("应有可用区");
    assert_eq!(z.zone, "cn-wlcb-01");
    assert!(z.is_vm());
}

#[test]
fn pick_zone_falls_back_to_container_zone() {
    // cn-bj2 只有容器可用区：无可部署区时应回退到第一个，而不是返回 None
    let c = client(MockTransport::always(200, ZONES_DOC));
    let z = c.pick_zone("cn-bj2").unwrap().expect("应回退到容器可用区");
    assert_eq!(z.zone, "cn-bj2-03");
    assert!(z.is_pod);
}

#[test]
fn pick_zone_returns_none_for_unknown_region() {
    let c = client(MockTransport::always(200, ZONES_DOC));
    assert!(c.pick_zone("mars-1").unwrap().is_none());
}

#[test]
fn zone_request_carries_action_region_zone_and_signature() {
    let mock = MockTransport::always(200, r#"{"RetCode":0,"ZoneInfo":[]}"#);
    let c = client(mock);
    c.zones().unwrap();
    let reqs = c.transport().requests();
    assert_eq!(reqs.len(), 1);
    let body = reqs[0].body.as_deref().unwrap();
    assert!(
        body.contains("Action=DescribeCompShareSupportZone"),
        "{body}"
    );
    assert!(body.contains("Region=cn-wlcb"), "{body}");
    assert!(body.contains("PublicKey=test-public-key"), "{body}");
    assert!(body.contains("Signature="), "{body}");
    // 表单编码
    assert_eq!(
        reqs[0].header("Content-Type"),
        Some("application/x-www-form-urlencoded")
    );
}

#[test]
fn zone_not_injected_for_region_only_scope() {
    let mock = MockTransport::always(200, r#"{"RetCode":0,"ZoneInfo":[]}"#);
    let c = client(mock);
    c.zones().unwrap();
    let body = c.transport().requests()[0].body.clone().unwrap();
    // DescribeCompShareSupportZone 只接受 Region
    assert!(!body.contains("Zone="), "{body}");
}

#[test]
fn zone_injected_for_instance_actions() {
    let mock = MockTransport::always(200, r#"{"RetCode":0,"UHostId":"uhost-1"}"#);
    let c = client(mock);
    c.stop_instance("uhost-1").unwrap();
    let body = c.transport().requests()[0].body.clone().unwrap();
    assert!(body.contains("Action=StopCompShareInstance"), "{body}");
    assert!(body.contains("UHostId=uhost-1"), "{body}");
    assert!(body.contains("Zone=cn-wlcb-01"), "{body}");
}

#[test]
fn business_failure_becomes_provider_error() {
    let mock = MockTransport::always(200, r#"{"RetCode":226604,"Message":"Resource not enough"}"#);
    let c = client(mock);
    let e = c.start_instance("u-1", None).unwrap_err();
    match &e {
        MnError::Provider { code, message, .. } => {
            assert_eq!(code, "226604");
            assert!(message.contains("无库存"), "{message}");
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(is_capacity_shortage(&e));
}

#[test]
fn capacity_shortage_detection_ignores_other_errors() {
    let mock = MockTransport::always(200, r#"{"RetCode":226601,"Message":"arrears"}"#);
    let c = client(mock);
    let e = c.stop_instance("u-1").unwrap_err();
    assert!(!is_capacity_shortage(&e), "欠费不属于容量问题：{e}");
}

#[test]
fn http_error_is_reported_with_status() {
    let mock = MockTransport::always(503, r#"{"Message":"gateway down"}"#);
    let c = client(mock);
    let e = c.available_types().unwrap_err();
    let s = e.to_string();
    assert!(s.contains("503"), "{s}");
    assert!(s.contains("gateway down"), "{s}");
}

#[test]
fn non_json_body_is_reported_without_leaking_key() {
    let mock = MockTransport::always(200, "<html>oops</html>");
    let c = client(mock);
    let e = c.available_types().unwrap_err();
    let s = e.to_string();
    assert!(s.contains("非 JSON"), "{s}");
    assert!(!s.contains("test-private-key"), "私钥泄漏：{s}");
}

#[test]
fn ret_code_accepts_string_form() {
    let mock = MockTransport::always(200, r#"{"RetCode":"0","ZoneInfo":[]}"#);
    let c = client(mock);
    assert!(c.zones().is_ok());
}

#[test]
fn schema_mismatch_is_explained() {
    let mock = MockTransport::always(200, r#"{"RetCode":0,"AvailableInstanceTypes":"nope"}"#);
    let c = client(mock);
    let e = c.available_types().unwrap_err();
    assert!(e.to_string().contains("结构与预期不符"), "{e}");
}

#[test]
fn create_sends_flat_disks_and_memory_in_mb() {
    let mock = MockTransport::always(200, r#"{"RetCode":0,"UHostIds":["uhost-new"]}"#);
    let c = client(mock);
    let req = CreateRequest {
        gpu_type: "4090".into(),
        gpu: 1,
        cpu: 16,
        memory_mb: 65536,
        image_id: "img-1".into(),
        machine_type: "G".into(),
        cpu_platform: "Auto".into(),
        charge_type: "Postpay".into(),
        disk_type: "CLOUD_SSD".into(),
        disk_size_gb: 100,
        name: Some("mangosteen-test".into()),
        remark: Some("managed-by-mangosteen".into()),
        quantity: None,
        login_mode: Some("Password".into()),
        password_b64: Some("cGFzc3dvcmQ=".into()),
    };
    let r = c.create_instance(&req).unwrap();
    assert_eq!(r.uhost_ids, vec!["uhost-new"]);

    let body = c.transport().requests()[0].body.clone().unwrap();
    assert!(body.contains("Action=CreateCompShareInstance"), "{body}");
    assert!(body.contains("GpuType=4090"), "{body}");
    assert!(body.contains("GPU=1"), "{body}");
    assert!(body.contains("CPU=16"), "{body}");
    // 创建必须自带密码：厂商自动生成的密码不通过 API 返回，
    // 拿不到就无法完成首次 SSH 免密配置（实测踩到 Permission denied）。
    assert!(body.contains("LoginMode=Password"), "{body}");
    assert!(body.contains("Password=cGFzc3dvcmQ%3D"), "{body}");
    // 内存必须是 MB
    assert!(body.contains("Memory=65536"), "{body}");
    // 磁盘必须扁平为 Disks.0.*
    assert!(body.contains("Disks.0.IsBoot=true"), "{body}");
    assert!(body.contains("Disks.0.Type=CLOUD_SSD"), "{body}");
    assert!(body.contains("Disks.0.Size=100"), "{body}");
    assert!(body.contains("CompShareImageId=img-1"), "{body}");
    assert!(body.contains("Name=mangosteen-test"), "{body}");
}

#[test]
fn terminate_sends_release_flag() {
    let mock = MockTransport::always(200, r#"{"RetCode":0,"UHostId":"u-1","InRecycle":"Yes"}"#);
    let c = client(mock);
    c.terminate_instance("u-1", true).unwrap();
    let body = c.transport().requests()[0].body.clone().unwrap();
    assert!(body.contains("Action=TerminateCompShareInstance"), "{body}");
    assert!(body.contains("ReleaseUDisk=true"), "{body}");
}

#[test]
fn monitor_uses_json_body_with_array_and_region() {
    let mock = MockTransport::always(200, r#"{"RetCode":0,"Data":{"List":[]}}"#);
    let c = client(mock);
    c.instance_monitor(&["uhost-1".to_string(), "uhost-2".to_string()])
        .unwrap();
    let req = c.transport().requests().remove(0);
    // 必须走 JSON 请求体：表单编码会被厂商判 210/230（真实调用验证）
    assert_eq!(
        req.header("content-type"),
        Some("application/json"),
        "监控接口必须用 JSON 请求体"
    );
    let body: serde_json::Value = serde_json::from_str(req.body.as_deref().unwrap()).unwrap();
    assert_eq!(body["Action"], "GetCompShareInstanceMonitor");
    // UHostIds 必须是真正的 JSON 数组
    assert_eq!(body["UHostIds"][0], "uhost-1");
    assert_eq!(body["UHostIds"][1], "uhost-2");
    // Region 必填且由客户端注入
    assert_eq!(body["Region"], "cn-wlcb");
    // 公钥与签名都在体里
    assert_eq!(body["PublicKey"], "test-public-key");
    assert!(body["Signature"]
        .as_str()
        .map(|s| !s.is_empty())
        .unwrap_or(false));
}

#[test]
fn monitor_signature_concatenates_array_elements() {
    // 用固定时钟无关的方式验证签名口径：直接调签名函数。
    let fields = serde_json::Map::from_iter([
        (
            "Action".to_string(),
            serde_json::Value::String("GetCompShareInstanceMonitor".to_string()),
        ),
        (
            "PublicKey".to_string(),
            serde_json::Value::String("pk".to_string()),
        ),
        (
            "Region".to_string(),
            serde_json::Value::String("cn-wlcb".to_string()),
        ),
        ("UHostIds".to_string(), serde_json::json!(["u-1", "u-2"])),
    ]);
    let got = crate::compshare::sign::signature_of_json("sk", &fields);
    // 手工按协议算：键有序 Action/PublicKey/Region/UHostIds，数组元素直接拼接
    let expect_src = "ActionGetCompShareInstanceMonitorPublicKeypkRegioncn-wlcbUHostIdsu-1u-2sk";
    assert_eq!(
        got,
        crate::compshare::sha1::hex_digest(expect_src.as_bytes())
    );

    // 对照：错误口径（逗号分隔 / JSON 字面量）必须得到不同结果，
    // 否则上面的断言无法证明「拼接方式」被正确实现
    let alt1 = got;
    let mut wrong = fields;
    wrong.insert(
        "UHostIds".to_string(),
        serde_json::Value::String("u-1,u-2".to_string()),
    );
    assert_ne!(
        alt1,
        crate::compshare::sign::signature_of_json("sk", &wrong)
    );
}

#[test]
fn monitor_omits_ids_when_empty() {
    let mock = MockTransport::always(200, r#"{"RetCode":0,"Data":{"List":[]}}"#);
    let c = client(mock);
    c.instance_monitor(&[]).unwrap();
    let req = c.transport().requests().remove(0);
    let body: serde_json::Value = serde_json::from_str(req.body.as_deref().unwrap()).unwrap();
    // 空数组语义 = 查该地域全部实例，不应传个空数组让服务端判非法
    assert!(body.get("UHostIds").is_none(), "{body}");
}

#[test]
fn monitor_parses_documented_response_sample() {
    // 文档「响应示例」原样
    let mock = MockTransport::always(
        200,
        r#"{
                "Action": "GetCompShareInstanceMonitorResponse",
                "RetCode": 0,
                "Data": {
                    "List": [{
                        "UHostId": "uhost-xxxx",
                        "Metrics": [{
                            "MetricKey": "uhost_cpu_used",
                            "Results": [{
                                "Values": [{"Timestamp": 1712563200, "Value": 35.2}]
                            }]
                        }]
                    }]
                }
            }"#,
    );
    let c = client(mock);
    let r = c.instance_monitor(&["uhost-xxxx".to_string()]).unwrap();
    assert_eq!(r.ret_code, 0);
    let inst = r.find("uhost-xxxx").unwrap();
    assert_eq!(inst.sampled_at(), 1_712_563_200);
    assert!((inst.value_of("uhost_cpu_used").unwrap() - 35.2).abs() < 1e-9);
    // 查不到的实例返回 None，而不是报错
    assert!(r.find("uhost-other").is_none());
}

#[test]
fn monitor_tolerates_null_data() {
    // 实例刚开机时厂商可能返回 Data/List 为 null
    let mock = MockTransport::always(200, r#"{"RetCode":0,"Data":null}"#);
    let c = client(mock);
    let r = c.instance_monitor(&["uhost-1".to_string()]).unwrap();
    assert!(r.data.list.is_empty());
    assert!(r.find("uhost-1").is_none());
}

#[test]
fn describe_ids_use_indexed_keys() {
    let mock = MockTransport::always(200, r#"{"RetCode":0,"UHostSet":[]}"#);
    let c = client(mock);
    c.describe_instances(Some(&["u-1".to_string(), "u-2".to_string()]), 20, 0)
        .unwrap();
    let body = c.transport().requests()[0].body.clone().unwrap();
    assert!(body.contains("UHostIds.0=u-1"), "{body}");
    assert!(body.contains("UHostIds.1=u-2"), "{body}");
}

#[test]
fn capacity_request_includes_disk_and_image() {
    let mock = MockTransport::always(
        200,
        r#"{"RetCode":0,"Specs":[{"Gpu":1,"Cpu":16,"Mem":64,"ResourceEnough":true}]}"#,
    );
    let c = client(mock);
    let req = CapacityRequest {
        gpu_type: "4090".into(),
        machine_type: "G".into(),
        cpu_platform: "Auto".into(),
        image_id: "img-1".into(),
        charge_type: "Postpay".into(),
        disk_type: "CLOUD_SSD".into(),
        disk_size_gb: 100,
    };
    let r = c.check_capacity(&req).unwrap();
    assert!(r.is_enough(1, 16, 64));
    let body = c.transport().requests()[0].body.clone().unwrap();
    assert!(
        body.contains("Action=CheckCompShareResourceCapacity"),
        "{body}"
    );
    assert!(body.contains("CompShareImageId=img-1"), "{body}");
    assert!(body.contains("Disks.0.Size=100"), "{body}");
}

#[test]
fn price_request_passes_memory_mb_and_optional_charge_type() {
    let mock = MockTransport::always(
        200,
        r#"{"RetCode":0,"PriceDetails":[{"ChargeType":"Postpay","Instance":2.5,"SystemDisks":0.0}]}"#,
    );
    let c = client(mock);
    let req = PriceRequest {
        gpu_type: "4090".into(),
        gpu: 1,
        cpu: 16,
        memory_mb: 65536,
        charge_type: Some("Postpay".into()),
        disk_type: "CLOUD_SSD".into(),
        disk_size_gb: 100,
    };
    let r = c.price(&req).unwrap();
    assert_float_eq(r.price_details[0].total(), 2.5);
    let body = c.transport().requests()[0].body.clone().unwrap();
    assert!(body.contains("Memory=65536"), "{body}");
    assert!(body.contains("ChargeType=Postpay"), "{body}");
}

#[test]
fn truncate_marks_ellipsis() {
    assert_eq!(truncate("abc", 10), "abc");
    assert!(truncate(&"x".repeat(50), 10).contains("已截断"));
}
