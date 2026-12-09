# 自动化执行记忆：Strata 2080 实例 qwen4-35b-a3b 最终验证

## 2026-12-08 00:30（首次执行）
- 结果：Step 1 开机即失败，任务按硬约束中止，未执行后续步骤。
- 命令：`/usr/local/bin/mangosteen cloud instances start compshare/uhost-1ylbgps464y6 --json` → Exit 70。
- 原始错误：`服务商 compshare 返回错误 [226604]：该规格当前无库存。... 厂商原文：This GPU type is currently out of resources. Please refresh or try again later.`
- 处理：遵循「不循环重试、不换实例、不创建新实例」；未 SSH、未删除任何远端文件、未销毁实例。
- 状态确认：开机失败后再次 list，uhost-1ylbgps464y6 仍 `stopped`；3 台实例全部 stopped，无残余计费。
- 二进制版本 0.2.0（12-07 23:57 构建），配置文件均在位。
- 远端已下载的 qwen4 模型/strata 引擎文件本次未做任何变更（实例关机无法 SSH，但也没有任何删除动作）。
- 后续：待厂商库存恢复后重跑本自动化即可；无需改代码。
