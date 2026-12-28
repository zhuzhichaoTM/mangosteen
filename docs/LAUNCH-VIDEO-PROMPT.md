# Mangosteen 15s 产品发布短视频提示词（文生视频 · 文字内嵌终版）

> 依据：`docs/MODELS-AND-DEPLOYMENT-ARCHIVE.md` 与 `README.md`。
> 本版核心：**文字与视频画面深度融合**——屏内文字（终端命令、弹窗、模型卡、标签）+ 主标题 + 落版文字共同叙事，视频本身就能讲清「这是什么、能干什么、给谁用」。

---

## 零、最终定稿（文生视频单条提示词，直接复制）

```text
15秒科技产品发布短片，16:9，1080p，30fps，电影级质感，深紫与莹白主色调，开场冷红警示色，强反差叙事，中文大字标题与画面深度融合、清晰可读、字体端正无乱码。

0–1.5秒（痛点）：深紫暗场，一台轻薄笔记本孤零零亮着，屏幕中央弹出冷红色大字中文提示「显存不足，无法运行」，加载条卡在3%，一块写着「125B」的巨大半透明阴影从上方压迫式压来，镜头缓慢推近，画面凝滞低沉；画面下方出现莹白大字「本地跑不动，就得换电脑吗？」。

1.5–5秒（翻转·主要功能）：一行清晰可读的命令「mangosteen deploy qwen3.8-27b-uncensored」在终端敲下，冷红瞬间炸裂为莹白与深紫光流；光流穿过三组发光刻度，依次浮出「显存 ✓ 内存 ✓ 磁盘 ✓」与「自动选最便宜合规GPU」，掠过云端GPU机柜并锁定一枚亮起的节点；光流沿加密隧道折返回笔记本，屏幕上浮出清晰大字「127.0.0.1:11516/v1」与「一条命令，自动选卡、自动部署」。镜头加速横移后折返收束，5秒处闪白转场。

5–10秒（支持模型）：深紫空间展开半透明全息矩阵，左侧杂乱的传统部署步骤光墙被一束莹白光坍缩成一行字「一行命令」；右侧四列发光标题依次点亮「llama.cpp」「Strata」「vLLM」「ComfyUI」，九张玻璃质感卡片按由小到大排布，卡片上清晰显示「Qwen2.5-0.5B」「Qwen3.8-27B」「Qwen3.8-27B-Uncensored」「Qwen3.6-35B-A3B」「Qwen4-35B-A3B」「Qwen3.8-Flash-125B」「Qwen4-35B-A3B-FP8」「Qwen3-0.6B-VLLM-Smoke」「MiniMax-H3」，两端大字对撞「125B / 256K」与「1行命令 · 142s · 零下载」；画面上方主标题「9大模型 · 4类引擎 · 64K起步 · 支持Agent工具调用」。镜头沿矩阵快速平滑横移，构图干净留白充足。

10–15秒（应用场景·落版）：三格快切，每格带清晰中文标签——①「WorkBuddy / Claude Code 工具调用」②「长文档与代码分析」③「音视频生成」；三格汇聚成一条莹白光带，价格数字跳到「¥0.00/小时」，云端机柜灯光温和熄灭，但包裹实例与权重的紫白光环依然静静发光，旁浮出大字「关机不销毁 —— 钱停了，模型还在」；最后1.5秒深紫背景上出现紫白圆形山竹徽标与品牌字「Mangosteen 山竹」，柔和光晕定格。

整体：所有中文文字均为大字、高对比、端正清晰可读，文字与光效融合为画面的一部分，无乱码、无错字、无多余文字；无真实人脸特写，无抖动变形，高级商业广告质感。
```

**负向提示词**：`文字乱码，错别字，模糊小字，扭曲变形的UI，人脸畸变，多余手指，画面抖动，闪烁，过曝，廉价塑料感，杂乱背景，水印，Logo变形，低分辨率，帧间不一致，雾状模糊`

**生成参数**：15s / 16:9 / 1080p / 30fps。若工具单次上限为 5s 或 10s，按 `0–5s / 5–10s / 10–15s` 分段生成后剪接。

---

## 一、文字 × 视频三层设计（灵魂所在）

| 层级 | 作用 | 具体文字 |
|---|---|---|
| 屏内文字 | 让画面像真实产品，建立可信度 | `显存不足，无法运行`、`mangosteen deploy qwen3.8-27b-uncensored`、`显存 ✓ 内存 ✓ 磁盘 ✓`、`127.0.0.1:11516/v1`、15 个模型名、5 个引擎名、`WorkBuddy / Claude Code 工具调用`、`¥0.00/小时` |
| 主标题 | 一句话讲清主张，制造反差 | `本地跑不动，就得换电脑吗？` → `一条命令，自动选卡、自动部署` → `15大模型 · 5类引擎 · 64K起步 · 支持Agent工具调用` → `关机不销毁 —— 钱停了，模型还在` |
| 落版文字 | 品牌记忆点 | `Mangosteen 山竹` + 紫白圆形山竹徽标 |

**三处情绪反差**：① 冷红「显存不足」→ 一行命令瞬间翻紫白；② `125B / 256K` 巨型压迫 → `1行命令 · 142s · 零下载` 轻巧化解；③ `¥0.00/小时` 机柜熄灯 → 「钱停了，模型还在」光环不灭。

**旁白（约 86 字，1.5s 处留半拍）**：「本地跑不动，不必买卡。一条命令，自动选最便宜的合规 GPU 并部署，只留一个本地接口。15 大模型、5 类引擎，覆盖对话、图像、音频与视频，64K 起步、支持工具调用；复杂部署，坍缩成一行命令。长文、多模态、音视频随用随开；关机停费，模型还在。」

**配乐**：0–1.5s 近乎静音只留风扇低鸣 → 1.5s 清脆「叮」切入 100–115 BPM 极简电子 → 5s 脉冲节拍 → 10s 三连切点 → 14s 柔和「咔」收束为温暖和弦；音量低于旁白 6–8 dB。

---

## 二、内容事实基线

| 类别 | 准确内容 |
|---|---|
| 主要功能 | 自动评估显存/内存/磁盘 → 价格·延迟·可用性·硬件四维选点 → llama.cpp / Strata / vLLM / ComfyUI / audio-service 自动部署 → `/model` 逐文件校验零下载 → SSH 隧道映射本地 `127.0.0.1:11516/v1`（OpenAI `/v1/chat/completions` + Anthropic `/v1/messages` + `/v1/images/*` + `/v1/audio/*`）→ 64K 红线、显式指定不满足 GPU 事前主动报错并推荐规格 → 关机不销毁、按量计费 |
| 支持模型 | 15 个内置模板：llama.cpp×3（`qwen2.5-0.5b`、`qwen3.8-27b`、`qwen3.8-27b-uncensored`）、Strata×3（`qwen3.6-35b-a3b`、`qwen4-35b-a3b`、`qwen3.8-flash-next-125b`）、vLLM×2（`qwen3-0.6b-vllm-smoke`、`qwen4-35b-a3b-fp8`）、ComfyUI×4（`minimax-h3`、`sdxl-base`、`z-image-turbo`、`qwen-image-edit-2511`）、audio-service×3（`kokoro-82m`、`whisper-large-v3-turbo`、`cosyvoice3-0.5b`）；0.5B→125B；8 个对话模型 ≥64K 上下文、最高 256K，全部支持 Agent 工具调用，媒体模型豁免 64K 红线 |
| 应用场景 | 本地算力不足弹性补位；`connect agent workbuddy / claude` 一键接入 WorkBuddy 与 Claude Code；60,014 prompt tokens 长输入、长文档与代码分析；多模态视觉；MiniMax-H3 7 条 ComfyUI 音视频工作流；图像生成/编辑与语音合成/转写 |
| 数字口径 | `15 模型`、`5 引擎`、`0.5B→125B`、`64K–256K`、`12/15 零下载`、`142s（指定实例复用实测）`；价格仅用「按量计费 · 关机即停费」，具体时价易变不上屏 |

---

## 三、兜底方案（若所用工具中文渲染不稳）

部分文生视频模型对长中文易出乱码。若试跑发现文字失真，用以下**纯视觉底片提示词**生成画面，再按 §一「文字 × 视频三层设计」的精确文案用剪映 / AE 后期叠字，画面构图与反差节奏完全一致：

```text
15-second abstract tech background, 16:9, 1080p, 30fps, deep purple (#2A0F45) to near-black gradient, luminous ivory-white (#F5F0FF) light streams, cold red (#FF3B4E) accent ONLY in the first 1.5 seconds, translucent glass panels with NO text and NO letters, subtle bokeh particles, volumetric light.

0–1.5s: stagnant dim frame, a single small cold-red warning glow, heavy dark shadow pressing from above, almost no motion.
1.5–5s: sudden burst — cold red flips to an ivory-white light stream through three glowing gauge rings, locks onto one distant node, returns through a curved tunnel into a glowing circular ring, accelerating camera drift.
5–10s: a cluttered wall of tiny light lines collapses into one clean beam; an expanding 4-column by 9-card holographic glass grid with violet filaments, strong tiny-vs-massive scale contrast, clean center negative space.
10–15s: three light beams converging into one glowing horizon ribbon, rack lights gently dimming while a soft circular purple halo stays lit, resolving and holding still.

No watermark, no glyphs, no characters, no readable UI, clean negative space for later typography overlay, premium minimal motion design.
```

---

## 四、文案事实校核表

| 发布文案 | 来源与口径 |
|---|---|
| 本地跑不动、不必买卡 / 一条命令自动部署 | README 顶部；归档 §5.1 |
| 自动选最便宜合规 GPU | README 顶部；归档 §一 |
| 64K 红线 / 12/15 命中 `/model` 零下载 | 归档 §一、§5.5 与 2026-12-28 现状补记 |
| 142s | 归档 §5.13，指定实例复用实测，非所有场景 |
| 15 模型、5 引擎、0.5B→125B、64K–256K | 归档 §一、§二 与现状补记；README「已支持模型验证列表」 |
| Agent 工具调用、WorkBuddy / Claude Code 接入 | 归档 §一、§6.1 |
| 关机不销毁、按量计费 | 归档 §六「收尾口径」；README 计费提醒 |
| 长文、多模态、MiniMax-H3 音视频工作流 | 归档 §2.2、§2.8、§2.9、§6.2 |
| `127.0.0.1:11516/v1` | 归档 §4.6；README「快速开始」 |

---

## 五、参数与生成建议

| 项 | 建议 |
|---|---|
| 时长 / 比例 | 15s；官网与横版发布 16:9，朋友圈 / 抖音 / 视频号 9:16（主体居中） |
| 分辨率 / 帧率 | 1080p（条件允许 4K 后导）、30fps |
| 生成策略 | 优先直接用 §零 文字内嵌版文生视频；若中文渲染失真，切 §三 纯视觉底片 + 后期叠字 |
| 一致性锚点 | 各段均带「深紫 + 莹白 + 山竹圆形徽标」描述，必要时上传同一张徽标图作首帧参考 |
