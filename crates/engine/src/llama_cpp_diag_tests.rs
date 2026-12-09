use super::build_stop_script;

/// 停止脚本必须按 `--port` 匹配进程，不能只依赖 pid 文件。
///
/// 现场：台账 engine_port=8080，远端真实进程跑在 `--port 8081`，
/// `llama-server.pid` 里是早已退出的旧 PID。旧判定式三项全真，
/// 于是删 pid 文件并报 stopped——一个进程都没杀，节点继续计费。
#[test]
fn stop_script_locates_process_by_port_flag() {
    let script = build_stop_script("/root/mangosteen", Some(8081));
    assert!(
        script.contains("--port 8081"),
        "必须按 --port 定位进程，否则端口漂移后停不掉：{script}"
    );
    assert!(
        script.contains("llama-server-8081.pid"),
        "必须引用该端口自己的 pid 文件：{script}"
    );
}

/// 停止后必须校验；校验失败要能报错，不能无条件成功。
#[test]
fn stop_script_verifies_before_reporting_success() {
    let script = build_stop_script("/root/mangosteen", Some(8081));
    assert!(script.contains("still-running"), "缺少失败出口：{script}");
    // cleanup 必须排在 echo stopped 之前（先确认、后删文件）
    let stopped = script.rfind("echo stopped").unwrap_or(0);
    let cleanup = script.rfind("rm -f").unwrap_or(0);
    assert!(cleanup < stopped, "删 pid 文件必须在确认停止之后：{script}");
    // 必须有 TERM → 等待 → KILL 的升级过程
    assert!(script.contains("kill -TERM"), "{script}");
    assert!(script.contains("kill -KILL"), "{script}");
    assert!(script.contains("sleep 0.5"), "{script}");
}

/// 不带端口（单模型兼容路径）必须退化为「杀掉所有 llama-server」，
/// 且不能误删其它端口的 pid 文件。
#[test]
fn unscoped_stop_falls_back_to_pkill_all() {
    let script = build_stop_script("/root/mangosteen", None);
    assert!(script.contains("pgrep -x llama-server"), "{script}");
    assert!(script.contains("llama-server-*.pid"), "{script}");
    assert!(
        !script.contains("--port"),
        "无端口模式不应出现端口匹配：{script}"
    );
}
