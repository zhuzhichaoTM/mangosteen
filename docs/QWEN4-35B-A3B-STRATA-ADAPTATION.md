# Qwen4-35B-A3B 在 Strata 上的完整适配方案

> 基于 Strata 最新源码（Niko1221/Strata，main 分支，2026-12-05）分析。
> 目标：让 `qwen4-35b-a3b`（4bit UD-Q4_K_M）在 Strata 引擎上正确识别并运行。
> 结论先行：**这不是 Mangosse 代码 bug，而是 Strata 引擎侧的架构适配问题**。qwen4-35b-a3b 是全新 `qwen4exp` 架构，需要「编译期几何 + GGUF 预处理 + 专用启动参数」三层适配，缺一不可。

---

## 一、系统分析

### 1.1 Strata 的模型识别机制

Strata 在启动时读取 GGUF 头部的 `general.architecture` 与几何元数据，去**编译期内置的模型大小表**里匹配。这张表由编译期选项 `-DSTRATA_GEOMETRY=<name>` 决定（`engine/cmake/strata_geometry.cmake`）：

- 默认 `flash_next`（Qwen3.8-Flash-Next，48 层/2560 embedding）
- 可选 `q4_lite` / `q4_mid` / `q4_big` / `q4_deep`（`engine/include/strata/core/geometries/*.hpp`）
- 也支持 `-DSTRATA_GEOMETRY_FILE=<path>` 指定树外几何头（新模型 day-one）

**现成发行版的 strata 二进制编译期是 `flash_next`，内置表里没有 qwen4-35b-a3b 的 40 层/2048 embedding，所以报 `this is not a model size Strata knows`。**

### 1.2 两个架构族（`qwen4_intake.py` 的 `FAMILY_ARCH`）

| 架构族 | 对应模型 | 后端 | 现状 |
|--------|---------|------|------|
| `qwen4exp` | **Qwen4-35B-A3B**（混合线性+稀疏注意力） | cuda/hip/sycl/metal | 新架构，需 q4_lite 几何 |
| `qwen35moe` | Qwen3.6-35B-A3B | cuda/hip | 已工作（现有模板） |

qwen4exp 不是 qwen3.x 的微调，是**全新的混合线性 + 稀疏注意力**架构（GDN + QSA 交替），所以不能靠改改参数名蒙混，必须编译期几何匹配。

### 1.3 q4_lite 几何（`q4_lite.hpp`，与 qwen4-35b-a3b 实测完全吻合）

| 字段 | q4_lite | qwen4-35b-a3b（官方 README） |
|------|---------|------------------------------|
| n_embd | 2048 | 2048（Hidden Dimension） |
| n_layers | 40 | 40（Number of Layers） |
| n_head | 16 | 16（Attention Heads Q） |
| n_head_kv | 2 | 2（KV Heads） |
| ssm_v_heads | 32 | 32（Linear Attention V） |
| hc_lr | 256 | - |
| n_expert | 256 | - |
| n_expert_used | 8 | - |
| n_ff / n_ff_shexp | 512 / 512 | - |
| n_mtp_layers | 1（blk.40 单独加载） | 1（MTP） |

### 1.4 失败根因（三层，逐层递进）

| 层 | 根因 | 可否 Mangosse 单独解决 |
|----|------|----------------------|
| L1 分片不完整 | 部署在 98.5% 时远端磁盘满，00001 截断、00002 缺失 | ✅ 换大磁盘节点重下/续传 |
| L2 架构不认识 | 现成 strata 二进制编译期 flash_next，内置表无 qwen4exp/q4_lite | ❌ 必须重编译 strata |
| L3 GGUF 布局不符 | 原始 GGUF 是 block_count 41 + 合并张量，strata qwen4exp 要 trunk40 + 拆分张量 + PLE 分离 | ❌ 必须预处理 GGUF |

---

## 二、三层适配模型

```
┌─────────────────────────────────────────────────────────────┐
│ L2 编译期几何  -DSTRATA_GEOMETRY=q4_lite                     │
│   → 启用 STRATA_WITH_LOOP + STRATA_Q4_OPT（qwen4 专用加速）  │
├─────────────────────────────────────────────────────────────┤
│ L3 GGUF 预处理  qwen4_split_gguf.py + iq_pack.py            │
│   → trunk40.gguf + pack-trunk40 + shard2 作 --ple-gguf      │
├─────────────────────────────────────────────────────────────┤
│ L1 启动参数  --pack/--native/--ple-gguf/--expert-profile...  │
│   → 与 llama.cpp / strata 默认模式完全不同                   │
└─────────────────────────────────────────────────────────────┘
```

---

## 三、具体实施方案

### 阶段 1：编译 strata 二进制（q4_lite 几何）

在**远端节点**（或 CI）编译，产出 `strata` 可执行文件：

```bash
# 依赖：cmake、ninja、CUDA toolkit（12.x）、gcc
cmake -S engine -B build-q4lite -G Ninja -DCMAKE_BUILD_TYPE=Release \
      -DSTRATA_ENABLE_CUDA=ON -DSTRATA_NATIVE_EXPERTS=ON \
      -DSTRATA_EXPERIMENTAL_SM60=ON \
      -DCMAKE_CUDA_ARCHITECTURES=70 \
      -DSTRATA_GEOMETRY=q4_lite
cmake --build build-q4lite --target strata -j 10
```

要点：
- `-DSTRATA_GEOMETRY=q4_lite` 是**硬性必需**，否则内置表不认识 qwen4-35b-a3b。
- `STRATA_Q4_OPT` 只在 `STRATA_ENABLE_CUDA=ON 且 NOT STRATA_ENABLE_HIP` 时启用（CUDA 专属加速）。
- `CMAKE_CUDA_ARCHITECTURES` 按节点 GPU 算力设：V100=70、P40=61（需 `STRATA_EXPERIMENTAL_SM60=ON`）、2080=75、3090=86。
- 产物 `build-q4lite/strata` 替换 Mangosse 的 `{workdir}/strata-bin/strata`。

> ⚠️ P40 是 Pascal 架构（sm_61），无 bf16，`iq_pack.py --compat-bf16` 必须加；V100（sm_70）原生支持 bf16。

### 阶段 2：GGUF 三步预处理（远端节点）

原始 `UD-Q4_K_M` 2 分片不能直接用，需转换：

```bash
# 第 1 步：切 trunk view（block_count 41 → 40，去掉 MTP blk.40，拆分合并张量）
python terminal/tools/qwen4_split_gguf.py \
    --gguf Qwen4-35B-A3B-UD-Q4_K_M-00001-of-00002.gguf \
    --out  qwen4-35b-a3b-trunk40.gguf

# 第 2 步：打包（兼容 bf16；P40 必须加 --compat-bf16，V100 可省）
python terminal/tools/iq_pack.py \
    --gguf qwen4-35b-a3b-trunk40.gguf --out pack-trunk40 --compat-bf16

# 第 3 步：shard 2（per_layer_token_embd.weight，IQ4_NL，11.5GB）作 --ple-gguf 单独加载
#   不转换，直接指向原始 00002-of-00002.gguf
```

产物：
- `qwen4-35b-a3b-trunk40.gguf`（--native / --native-dense-gguf）
- `pack-trunk40`（--pack）
- `Qwen4-35B-A3B-UD-Q4_K_M-00002-of-00002.gguf`（--ple-gguf，原样）

### 阶段 3：生成 expert profile

```bash
python terminal/tools/make_profile.py --no-base --n-layer 40 --n-expert 256 \
    --out expert-profile.bin
```

> `--expert-cache auto` 按 profile 排名填充显存槽位。qwen4-35b-a3b 是 40 层 × 256 专家，必须用 `--n-layer 40 --n-expert 256`（make_profile.py 默认 48/512 是 Flash-Next 的）。

### 阶段 4：strata 启动参数（专用，非默认模式）

```bash
./strata \
  --pack pack-trunk40 \
  --native qwen4-35b-a3b-trunk40.gguf \
  --native-dense-gguf qwen4-35b-a3b-trunk40.gguf \
  --ple-gguf Qwen4-35B-A3B-UD-Q4_K_M-00002-of-00002.gguf \
  --expert-profile expert-profile.bin \
  --expert-cache auto \
  --prefill 4096 \
  --max-context 32768 \
  --kv fp16 \
  --spec 2 \
  --vram-reserve-mib 512 \
  --port 8081 \
  --access local
```

参数映射表：

| 语义 | 参数 | 取值来源 |
|------|------|---------|
| 主权重包 | `--pack` | pack-trunk40 |
| 主权重 GGUF | `--native` / `--native-dense-gguf` | trunk40.gguf（两者同名，避免重复检测） |
| PLE/engram 表 | `--ple-gguf` | shard 2（00002） |
| 专家缓存排名 | `--expert-profile` | expert-profile.bin |
| 专家缓存策略 | `--expert-cache auto` | - |
| prefill 块 | `--prefill` | 4096（可调） |
| 上下文 | `--max-context` | Mangosse plan.context_size（模板 65536） |
| KV 精度 | `--kv` | fp16（推荐 int8 更省） |
| 投机解码 | `--spec 2` | lookup drafting（qwen4 MTP 暂不支持） |
| 显存预留 | `--vram-reserve-mib` | 512 |

### 阶段 5：Mangosse StrataEngine 代码适配

当前 `crates/engine/src/strata.rs` 的 `adapt_launch_args` 只处理 `--model-path` 目录复用（qwen35moe 默认模式），**不适用于 qwen4exp**。需增加 qwen4 分支。

#### 5.1 判定 qwen4exp

通过模板 `family: qwen4`（或 args 中 `--family qwen4`）判定。建议在 `LocalPlan` 或 `extra_args` 中透传 family。

#### 5.2 `adapt_launch_args` 改造（伪代码）

```rust
fn adapt_launch_args(&self, args: &mut Vec<String>, model_path: &str, _alias: Option<&str>) {
    let is_qwen4 = args.iter().any(|a| a == "--family")
        && args.iter().position(|a| a == "--family")
            .and_then(|i| args.get(i + 1))
            .map(|v| v.eq_ignore_ascii_case("qwen4"))
            .unwrap_or(false);

    if is_qwen4 {
        // qwen4exp 专用路径：移除 --family/--model，改用 --pack/--native/--ple-gguf
        // model_path 指向预处理后的 trunk40 目录
        // 追加 --expert-profile / --expert-cache auto / --prefill 4096
        // --max-context 取 plan.context_size（已在 strata_args 注入）
        // --kv 取模板 cache_k
        // --vram-reserve-mib 512
        // --spec 2
        return self.adapt_qwen4_args(args, model_path);
    }
    // 现有 --model-path 目录复用逻辑（qwen35moe 等）
    // ... 原逻辑不变 ...
}
```

#### 5.3 `model_download_dir` 与预处理钩子

qwen4 需要两分片 + 预处理产物。建议在 `provision.rs` 的 `download_model_node` 之后增加「预处理步骤」：
- 下载原始 2 分片 + mmproj 到 `{wd}/models/qwen4/ud-q4_k_m/`
- 执行 `qwen4_split_gguf.py` + `iq_pack.py` 生成 trunk40 + pack
- shard 2 保持原位作 --ple-gguf

> 若暂不改动 Mangosse 编排，可先「手动预处理 + Mangosse 仅启动」（路径 B），验证通过后再自动化（路径 A）。

### 阶段 6：部署验证

```bash
# 换大显存节点（2080 8GB 不可行）
mangosteen deploy qwen4-35b-a3b --gpu-model V100S --watch
# 或 P40（24GB，勉强，需 --compat-bf16）
mangosteen deploy qwen4-35b-a3b --gpu-model P40 --watch
```

验证：
1. `mangosteen status` → ready + active
2. `curl http://127.0.0.1:11516/v1/models` → qwen4-35b-a3b 出现
3. `curl .../v1/chat/completions` → 正常返回
4. 长上下文 needle 测试（可选）

---

## 四、Mangosse 代码改动清单

| 文件 | 改动 | 状态 |
|------|------|------|
| `crates/core/src/template/qwen4_35b_a3b.rs` | 新建模板（family:qwen4, UD-Q4_K_M, 2分片+mmproj, SHA256, q4_lite 架构参数） | ✅ 已完成 |
| `crates/engine/src/strata.rs` `adapt_launch_args` | 增加 qwen4exp 分支（--pack/--native/--ple-gguf 模式） | ⏳ 待做 |
| `crates/engine/src/strata.rs` `model_download_dir` | qwen4 两分片 + ple-gguf 目录布局 | ⏳ 待做 |
| `crates/orchestration/src/provision.rs` | 下载后增加 GGUF 预处理钩子（可选，路径 A） | ⏳ 可选 |
| `crates/core/src/model.rs` `find_by_name` | qwen4-35b-a3b 兜底 ModelSpec（可选） | ⏳ 可选 |

---

## 五、硬件选型与资源估算

### 5.1 显存可行性

qwen4-35b-a3b 权重 32.77 GiB（4bit），Strata 分层加载（显存只覆盖 KV + 专家热缓存）：

| GPU | 显存 | 可行性 | 说明 |
|-----|------|--------|------|
| RTX 2080 | 8 GiB | ❌ | 显存不足，专家热缓存放不下 |
| RTX 3080TI | 12 GiB | ❌ | 显存不足 |
| P40 | 24 GiB | ⚠️ 勉强 | 24 GiB，需关 vision/mtp，无并发余量，Pascal 无 bf16 |
| RTX 3090 | 24 GiB | ⚠️ 勉强 | 同上 |
| V100S | 32 GiB | ✅ 推荐 | 单卡最小可行，官方测试用 3×V100 16GB |
| RTX 4090 | 24 GiB | ⚠️ 勉强 | 24 GiB |

### 5.2 内存/磁盘

- 内存：≥ 40 GiB（2080 节点 40 GiB 够，但显存不够）
- 磁盘：≥ 80 GiB（权重 33 GiB + 预处理产物 + 引擎 + 系统；2080 节点磁盘不足是之前失败主因）

### 5.3 KV Cache（int8，推荐）

| 上下文 | KV (int8) |
|--------|-----------|
| 32K | 0.32 GiB |
| 256K | 2.6 GiB |
| 1M | 10.3 GiB（需 pinned RAM） |

---

## 六、风险与限制

| 风险 | 说明 | 缓解 |
|------|------|------|
| **2080 不可行** | 8 GiB 显存无法承载 qwen4-35b-a3b | 换 V100S/P40 |
| **MTP 不支持** | qwen4 的 hc_* 布局，runtime core/mtp.cpp 是 fc_* | `--spec 2` 走 lookup drafting，不下载 MTP |
| **预处理复杂** | GGUF 三步转换依赖 strata 工具链 | 先手动预处理验证，再自动化 |
| **编译期绑定** | strata 二进制必须 q4_lite 编译，与 flash_next 二进制不兼容 | 独立编译，按节点 GPU arch 设 CMAKE_CUDA_ARCHITECTURES |
| **P40 无 bf16** | Pascal 架构 | `iq_pack.py --compat-bf16` |
| **磁盘不足** | 预处理产物 + 权重需 ~80 GiB | 选大磁盘节点 |

---

## 七、验收标准

1. `strata --version` 显示 q4_lite 几何（编译成功）。
2. `qwen4_intake.py` 对预处理产物判定 case A（runs now）。
3. `mangosteen status` → qwen4-35b-a3b ready + active。
4. `/v1/models` 返回 qwen4-35b-a3b。
5. `/v1/chat/completions` 正常返回（非乱码）。
6. 32K 上下文 needle 测试召回正确。
7. 验证通过后 `mangosteen stop <部署ID> --yes` 关节点。

---

## 八、两条实施路径

| 路径 | 自动化程度 | 适用 |
|------|-----------|------|
| **A 全自动** | Mangosse 编排 strata 编译 + GGUF 预处理 + 启动 | 长期方案，需改 provision.rs |
| **B 半自动** | 手动编译 strata + 手动预处理 GGUF，Mangosse 仅启动 | 先验证可行性，推荐起步 |

建议先走路径 B 验证 qwen4-35b-a3b 能跑通，再投入路径 A 自动化。

---

> 一句话结论：qwen4-35b-a3b 是 Strata 的全新 qwen4exp 架构，必须「q4_lite 编译期几何 + GGUF 三步预处理 + 专用启动参数」三层齐备才能运行；2080 8 GiB 显存不可行，推荐 V100S 32 GiB；Mangosse 侧需增加 `adapt_launch_args` 的 qwen4 分支。