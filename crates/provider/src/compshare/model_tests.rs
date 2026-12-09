use super::*;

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
fn parses_documented_instance_sample() {
    // 文档「响应示例」原样
    let body = r#"{
            "Action": "DescribeCompShareInstanceResponse",
            "RetCode": 0,
            "TotalCount": 1,
            "UHostSet": [{
                "UHostId": "uhost-xxxx",
                "Name": "my-gpu-instance",
                "State": "Running",
                "Zone": "cn-wlcb-01",
                "Region": "cn-wlcb",
                "MachineType": "G",
                "CPU": 16,
                "Memory": 65536,
                "GPU": 1,
                "GpuType": "4090",
                "ChargeType": "Month",
                "CreateTime": 1712563200,
                "CompShareImageId": "compshareImage-xxxx",
                "CompShareImageName": "PyTorch 2.1",
                "InstanceType": "Container",
                "OsType": "Linux",
                "SshLoginCommand": "ssh root@x.x.x.x -p 60022",
                "IPSet": [{"IPId": "eip-xxxx", "IP": "203.0.113.10", "IPMode": "IPv4", "Type": "Bgp"}],
                "DiskSet": [],
                "SupportWithoutGpuStart": true
            }]
        }"#;
    let r: DescribeInstancesResponse = serde_json::from_str(body).unwrap();
    assert_eq!(r.ret_code, 0);
    assert_eq!(r.total_count, 1);
    let h = &r.uhost_set[0];
    assert_eq!(h.id, "uhost-xxxx");
    assert_eq!(h.state, "Running");
    assert_eq!(h.memory_mb, 65536);
    assert_eq!(h.gpu, 1);
    assert_eq!(h.primary_ip(), Some("203.0.113.10"));
    assert!(h.support_without_gpu_start);
}

#[test]
fn null_lists_are_treated_as_empty() {
    // 实测发现：厂商在没有匹配结果时返回 `"ImageSet": null`，
    // 而不是 `[]`。默认 Vec 反序列化会报
    // `invalid type: null, expected a sequence`，把「无数据」误判成协议错误。
    let imgs: ImagesResponse =
        serde_json::from_str(r#"{"RetCode":0,"TotalCount":0,"ImageSet":null}"#).unwrap();
    assert!(imgs.image_set.is_empty());
    assert_eq!(imgs.total_count, 0);

    let inst: DescribeInstancesResponse =
        serde_json::from_str(r#"{"RetCode":0,"TotalCount":0,"UHostSet":null}"#).unwrap();
    assert!(inst.uhost_set.is_empty());

    let zones: ZonesResponse = serde_json::from_str(r#"{"RetCode":0,"ZoneInfo":null}"#).unwrap();
    assert!(zones.zones.is_empty());

    let types: AvailableTypesResponse =
        serde_json::from_str(r#"{"RetCode":0,"AvailableInstanceTypes":null}"#).unwrap();
    assert!(types.types.is_empty());

    let cap: CapacityResponse = serde_json::from_str(r#"{"RetCode":0,"Specs":null}"#).unwrap();
    assert!(cap.specs.is_empty());

    let price: PriceResponse =
        serde_json::from_str(r#"{"RetCode":0,"PriceDetails":null}"#).unwrap();
    assert!(price.price_details.is_empty());

    let create: CreateInstanceResponse =
        serde_json::from_str(r#"{"RetCode":0,"UHostIds":null,"Warning":null}"#).unwrap();
    assert!(create.uhost_ids.is_empty());
    assert!(create.warning.is_empty());
}

#[test]
fn nested_nulls_do_not_break_instance_parsing() {
    // 实例内部的列表字段同样可能为 null
    let r: DescribeInstancesResponse =
        serde_json::from_str(r#"{"RetCode":0,"UHostSet":[{"UHostId":"u-1","IPSet":null}]}"#)
            .unwrap();
    assert_eq!(r.uhost_set[0].id, "u-1");
    assert!(r.uhost_set[0].primary_ip().is_none());

    // 机型表内的嵌套列表
    let t: AvailableTypesResponse = serde_json::from_str(
        r#"{"RetCode":0,"AvailableInstanceTypes":[
                {"Name":"4090","Status":"Normal","MachineSizes":null}
            ]}"#,
    )
    .unwrap();
    assert!(t.types[0].machine_sizes.is_empty());
}

#[test]
fn parses_documented_zone_sample() {
    // 文档「响应示例」原样，逐字段核对
    let body = r#"{
            "Action": "DescribeCompShareSupportZoneResponse",
            "RetCode": 0,
            "request_uuid": "e897f547-bd2d-44dd-9de0-415017aa65ad",
            "ZoneInfo": [
                {"Region":"cn-wlcb","RegionId":1000039,"Zone":"cn-wlcb-01","ZoneId":10027,"Describe":"华北二A","IsPod":false},
                {"Region":"cn-sh2","RegionId":1000009,"Zone":"cn-sh2-02","ZoneId":8200,"Describe":"上海二B","IsPod":false},
                {"Region":"cn-bj2","RegionId":1000001,"Zone":"cn-bj2-03","ZoneId":5001,"Describe":"华北一C","IsPod":true},
                {"Region":"cn-sh2","RegionId":1000009,"Zone":"cn-sh2-01","ZoneId":8100,"Describe":"上海二A","IsPod":true},
                {"Region":"cn-sh2","RegionId":1000009,"Zone":"cn-sh2-03","ZoneId":8300,"Describe":"上海二C","IsPod":true}
            ]
        }"#;
    let r: ZonesResponse = serde_json::from_str(body).unwrap();
    assert_eq!(r.ret_code, 0);
    // request_uuid 必须保留：报障时厂商要它
    assert_eq!(r.request_uuid, "e897f547-bd2d-44dd-9de0-415017aa65ad");
    assert_eq!(r.zones.len(), 5);

    // 第一项逐字段核对
    let first = &r.zones[0];
    assert_eq!(first.region, "cn-wlcb");
    assert_eq!(first.region_id, 1_000_039);
    assert_eq!(first.zone, "cn-wlcb-01");
    assert_eq!(first.zone_id, 10_027);
    assert_eq!(first.describe, "华北二A");
    assert!(!first.is_pod);
}

#[test]
fn zone_helpers_classify_vm_vs_container() {
    let body = r#"{"RetCode":0,"ZoneInfo":[
            {"Region":"cn-wlcb","Zone":"cn-wlcb-01","Describe":"华北二A","IsPod":false},
            {"Region":"cn-sh2","Zone":"cn-sh2-02","Describe":"上海二B","IsPod":false},
            {"Region":"cn-bj2","Zone":"cn-bj2-03","Describe":"华北一C","IsPod":true},
            {"Region":"cn-sh2","Zone":"cn-sh2-01","Describe":"上海二A","IsPod":true},
            {"Region":"cn-sh2","Zone":"cn-sh2-03","Describe":"上海二C","IsPod":true}
        ]}"#;
    let r: ZonesResponse = serde_json::from_str(body).unwrap();

    // 虚机可用区只有 2 个
    let vm = r.deployable();
    assert_eq!(vm.len(), 2);
    assert!(vm.iter().all(|z| z.is_vm()));
    assert_eq!(vm[0].describe, "华北二A");
    assert_eq!(vm[1].describe, "上海二B");

    // 地域去重，保持厂商返回顺序
    assert_eq!(r.regions(), vec!["cn-wlcb", "cn-sh2", "cn-bj2"]);

    // 按地域筛选
    let sh = r.zones_in_region("cn-sh2");
    assert_eq!(sh.len(), 3);
    assert!(sh.iter().all(|z| z.region == "cn-sh2"));
    // 大小写不敏感
    assert_eq!(r.zones_in_region("CN-WLCB").len(), 1);
    assert!(r.zones_in_region("nowhere").is_empty());
}

#[test]
fn zone_resource_kind_and_label() {
    let vm = ZoneInfo {
        region: "cn-wlcb".into(),
        zone: "cn-wlcb-01".into(),
        is_pod: false,
        ..Default::default()
    };
    assert_eq!(vm.resource_kind(), "云主机");
    assert_eq!(vm.scope_label(), "cn-wlcb/cn-wlcb-01");
    assert!(vm.is_deployable());

    let pod = ZoneInfo {
        region: "cn-bj2".into(),
        zone: "cn-bj2-03".into(),
        is_pod: true,
        ..Default::default()
    };
    assert_eq!(pod.resource_kind(), "容器");
    // 容器可用区不可部署（无独立虚机、不能 SSH）
    assert!(!pod.is_deployable());
}

#[test]
fn zone_without_ids_still_parses() {
    // 文档未承诺 ID 一定有值；缺失不应导致解析失败
    let r: ZonesResponse = serde_json::from_str(
        r#"{"RetCode":0,"ZoneInfo":[{"Region":"cn-wlcb","Zone":"cn-wlcb-01"}]}"#,
    )
    .unwrap();
    assert_eq!(r.zones[0].region_id, 0);
    assert_eq!(r.zones[0].zone_id, 0);
    assert_eq!(r.zones[0].describe, "");
    // 缺字段时仍可部署（虚机默认 false）
    assert!(r.zones[0].is_deployable());
}

#[test]
fn zone_image_type_compatibility() {
    // 实测数据：容器可用区把 System/Other 列为不支持
    let container = ZoneInfo {
        region: "cn-bj2".into(),
        zone: "cn-bj2-03".into(),
        is_pod: true,
        unsupported_image_types: vec!["System".into(), "Other".into()],
        ..Default::default()
    };
    assert!(!container.supports_image_type("System"));
    assert!(!container.supports_image_type("system")); // 大小写不敏感
    assert!(container.supports_image_type("App"));
    assert!(!container.supports_system_image());
    // 容器区本身已不可部署
    assert!(!container.is_ready_for_deploy("System"));

    // 上海二B：支持 System，但不支持 Community
    let sh2 = ZoneInfo {
        region: "cn-sh2".into(),
        zone: "cn-sh2-02".into(),
        is_pod: false,
        unsupported_image_types: vec!["Community".into()],
        ..Default::default()
    };
    assert!(sh2.supports_system_image());
    assert!(!sh2.supports_image_type("Community"));
    // 系统镜像可用 → 可部署
    assert!(sh2.is_ready_for_deploy("System"));
    // 社区镜像不可用 → 不可部署
    assert!(!sh2.is_ready_for_deploy("Community"));

    // 空镜像类型视为不限制
    assert!(container.supports_image_type(""));
}

#[test]
fn zone_parses_undocumented_fields() {
    // 实测响应含文档未列出的 DisableImageSync / UnsupportedImageTypes
    let body = r#"{"RetCode":0,"ZoneInfo":[{
            "Describe":"上海二B","DisableImageSync":false,"IsPod":false,
            "Region":"cn-sh2","RegionId":1000009,
            "UnsupportedImageTypes":["Community"],
            "Zone":"cn-sh2-02","ZoneId":8200
        }]}"#;
    let r: ZonesResponse = serde_json::from_str(body).unwrap();
    let z = &r.zones[0];
    assert_eq!(z.unsupported_image_types, vec!["Community"]);
    assert!(!z.disable_image_sync);
}

#[test]
fn missing_optional_fields_do_not_fail_parsing() {
    let body = r#"{"RetCode":0,"UHostSet":[{"UHostId":"u-1"}]}"#;
    let r: DescribeInstancesResponse = serde_json::from_str(body).unwrap();
    assert_eq!(r.uhost_set[0].id, "u-1");
    assert_eq!(r.uhost_set[0].cpu, 0);
    assert!(r.uhost_set[0].primary_ip().is_none());
}

#[test]
fn parses_available_types_sample() {
    let body = r#"{
            "RetCode": 0,
            "AvailableInstanceTypes": [{
                "Name": "4090",
                "Zone": "cn-wlcb-01",
                "Status": "Normal",
                "Description": "RTX40系",
                "MachineSizes": [
                    {"Gpu": 1, "Collection": [{"Cpu": 16, "Memory": [64, 94], "MinimalCpuPlatform": ["Amd/Epyc2"]}]},
                    {"Gpu": 2, "Collection": [{"Cpu": 32, "Memory": [128, 192]}]}
                ],
                "GraphicsMemory": {"Value": 24, "Rate": 3}
            }]
        }"#;
    let r: AvailableTypesResponse = serde_json::from_str(body).unwrap();
    let t = &r.types[0];
    assert!(t.is_on_sale());
    assert_eq!(t.graphics_memory.as_ref().map(|g| g.value_gb), Some(24));
    assert_eq!(t.machine_sizes.len(), 2);
    assert_eq!(t.machine_sizes[0].collection[0].memory_gb, vec![64, 94]);
}

#[test]
fn sold_out_is_not_on_sale() {
    let mut t = AvailableInstanceType {
        status: "SoldOut".into(),
        ..Default::default()
    };
    assert!(!t.is_on_sale());
    t.status = "normal".into();
    assert!(t.is_on_sale());
}

#[test]
fn capacity_lookup_is_conservative() {
    let body = r#"{"RetCode":0,"Specs":[
            {"Gpu":1,"Cpu":16,"Mem":32,"ResourceEnough":true},
            {"Gpu":2,"Cpu":32,"Mem":128,"ResourceEnough":false}
        ]}"#;
    let r: CapacityResponse = serde_json::from_str(body).unwrap();
    assert!(r.is_enough(1, 16, 32));
    assert!(!r.is_enough(2, 32, 128));
    // 未出现的组合一律视为不可用
    assert!(!r.is_enough(1, 16, 64));
}

#[test]
fn price_detail_sums_all_components() {
    let body = r#"{"RetCode":0,"PriceDetails":[
            {"ChargeType":"Month","Instance":1068.0,"SystemDisks":120.0}
        ]}"#;
    let r: PriceResponse = serde_json::from_str(body).unwrap();
    assert_float_eq(r.price_details[0].total(), 1188.0);

    let d = PriceDetail {
        instance: Some(1.5),
        disks: Some(0.5),
        system_disks: Some(0.2),
        image: Some(0.1),
        ..Default::default()
    };
    assert!((d.total() - 2.3).abs() < 1e-9);
}

#[test]
fn price_detail_without_values_is_zero() {
    assert_float_eq(PriceDetail::default().total(), 0.0);
}

#[test]
fn parses_images_and_zones() {
    let imgs: ImagesResponse = serde_json::from_str(
            r#"{"RetCode":0,"TotalCount":1,"ImageSet":[{"CompShareImageId":"img-1","Name":"PyTorch 2.1","ImageType":"System","Author":"UCloud","Status":"Available","Tags":["深度学习"]}]}"#,
        )
        .unwrap();
    assert_eq!(imgs.image_set[0].id, "img-1");
    assert_eq!(imgs.image_set[0].tags.len(), 1);

    let zones: ZonesResponse = serde_json::from_str(
            r#"{"RetCode":0,"ZoneInfo":[{"Region":"cn-wlcb","Zone":"cn-wlcb-01","Describe":"华北二A","IsPod":false}]}"#,
        )
        .unwrap();
    assert_eq!(zones.zones[0].zone, "cn-wlcb-01");
    assert!(!zones.zones[0].is_pod);
}

#[test]
fn create_response_collects_ids_and_warnings() {
    let r: CreateInstanceResponse = serde_json::from_str(
            r#"{"Action":"CreateCompShareInstanceResponse","RetCode":0,"UHostIds":["uhost-1"],"Warning":["库存紧张"]}"#,
        )
        .unwrap();
    assert_eq!(r.uhost_ids, vec!["uhost-1"]);
    assert_eq!(r.warning.len(), 1);
}

#[test]
fn primary_ip_prefers_bgp() {
    let h = UHost {
        ip_set: vec![
            IpInfo {
                ip: "10.0.0.1".into(),
                kind: "Internal".into(),
                mode: "IPv4".into(),
            },
            IpInfo {
                ip: "1.2.3.4".into(),
                kind: "Bgp".into(),
                mode: "IPv4".into(),
            },
        ],
        ..Default::default()
    };
    assert_eq!(h.primary_ip(), Some("1.2.3.4"));

    // 无 BGP 时退回第一个非空
    let h2 = UHost {
        ip_set: vec![
            IpInfo {
                ip: String::new(),
                kind: "Bgp".into(),
                mode: "IPv4".into(),
            },
            IpInfo {
                ip: "5.6.7.8".into(),
                kind: "Other".into(),
                mode: "IPv4".into(),
            },
        ],
        ..Default::default()
    };
    assert_eq!(h2.primary_ip(), Some("5.6.7.8"));
}
