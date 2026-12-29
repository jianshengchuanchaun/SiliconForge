# SiliconForge Studio

**v0.25.0** · [多策略 ECO 与版图对比](docs/agent-center.md#v0250) · 在三个独立副本上复验，按最差时序、物理检查与面积筛选，逐网检查版图差异。[外部寄生提取](docs/extractor.md)

[桌面工作区](docs/studio.md) · [设计规范](DESIGN.md) · Ctrl+K 搜索工具或工程，Ctrl+B 切换导航。

**v0.23 Agent 中心**　在 **连接管理** 中接入本地 Codex、Qwen 和兼容 Chat Completions 的 API。在 **任务编排** 输入中英文指令，核对计划后启动。Codex 与托管的 Qwen 可在本机逐阶段决策。远程复核需单次授权，发送范围限于预览的标准化摘要。[连接与副本修复示例](docs/agent-center.md)

**v0.22 统一验证**　在 **验证管理器** 中运行四态 RTL 与门级仿真、综合与布线后等价、SDF 延时反标，查看 STA 和物理检查结果。Agent 可为内置参考设计生成自检 Testbench，点击问题可跳转到 RTL 或定位版图，在独立副本上修复受支持的故障并复验。[操作说明与可复现实例](docs/verification.md)。

**v0.21 逻辑验证**　在 **RTL 编辑** 里高亮 Verilog，点击错误跳到对应行列，直接仿真草稿并查看波形。在 **逻辑综合** 里做综合后等价检查和门级仿真，在 **布线** 里对重建的网表再次证明。点击 **串联检查** 可以连续执行这三项。[六周期计数器、RV32I 参考激励及安装说明](docs/logic.md)。Rust 编辑器可离线使用，仿真和证明需要另装 Python、Yosys 和求解器。

**v0.20 流水线与时序**　新增[五级流水线 RV32I](examples/rv32pipe/README.md)、[MiniSoC 自检](examples/minisoc/README.md)、寄存器数据端延迟链和时序加权分区。打开 **验证管理器 → 本地分析** 可执行[多工况 SPEF 回标](docs/backannotation.md)和[接触电阻与活动率分析](docs/power.md)。[提取预算预检](docs/extractor.md)可以在 Linux 运行工具前核对可用资源。一次本地流水线试验在填充后内部 RC 估算下达到 100 MHz，完整独立提取及时序复核尚未通过。

**v0.19 处理器与验证**　在 **验证管理器 → 本地分析** 中对照 RTL 与映射网表，检查静态压降和电迁移，或核对外部寄生提取回执。Agent 可针对短路径、局部拥塞、供电线宽和已定位的过孔包围错误生成副本。新示例覆盖 RV32I 的 40 条基础指令。外部 RC 清单独立保存，多工况 STA 仍采用内部填充后估算。[操作与边界](docs/analyses.md) · [电源模型](docs/power.md) · [处理器接口](examples/rv32i/README.md)

**v0.18 填充后时序优化**　在 **自动修复与时序收敛** 中读取实际受检版图，提取填充带来的附加电容，查看各工况的负载和转换超限。可在副本上调整布局布线、驱动档位或插入成对反相器，重新填充后再核对物理检查与 STA。工作台区分填充前后估算。原版报告与人工复核状态保留。[使用说明](docs/closure.md)

**v0.17 验证与修复**　在工作台切换浅色和深色。打开 **验证管理器** 核对原始报告、查看指定任务的进度。进入 **自动修复与时序收敛**，在副本上搜索时序方案、比较两轮验证。提交物理复验需要可信适配器和单次授权。[操作与边界](docs/closure.md)

**统一工作台**　点击最近工程名称，再选择设计工具。**工程师模式**分步执行，**Agent 模式**可以串联本地综合、布局、布线、GDS 和可选的 STA。在新一轮结果中点 **验证本轮版图**，可将新 GDS 交给物理验证模块。发行包的 **示例工程** 使用合成单元。[工作台使用说明](docs/studio.md)

**v0.15 数字实现**　从 **Backend → RTL flow → Pipelined ALU** 编译公开合成示例。在 **Design DB** 中展开 RTL 实例树、时钟分支和多工况时序路径。新增 32×32 双读单写寄存器组、32 位宽 16 深度 FIFO 和十条指令的 RV32I 子集示例源码。[运行方式与边界](docs/digital.md) · [实现与开源参考](ARCHITECTURE.md)

遇到数据输入保持违例时，`siliconforge db tune-hold DB NEW_DIR 4` 在独立工程里选取最多四个数据端口，各加一对反相器，重新执行实现和多工况时序检查。[查看自动修复条件](docs/digital.md)

[English](README.md) · **简体中文** &nbsp; | &nbsp; [下载](https://github.com/jianshengchuanchaun/SiliconForge/releases/latest) · [构建记录](https://github.com/jianshengchuanchaun/SiliconForge/actions/workflows/desktop.yml) · [命令参考](commands.json) · [验证记录](VALIDATION.md) · [MIT](LICENSE)

**SiliconForge 把数字后端、版图编辑、物理验证和人工审阅放在同一个 Rust 工作区。** Agent 可以从已映射网表生成分层 GDS，直接交给已授权的 Calibre 执行 DRC 和 LVS，在原版图上定位报错。基础编辑与数字样例离线运行。支持 Windows 和 Linux，模型可选。

既有 **32-bit counter** 和 **8-bit ALU** 可继续使用单角示例。新的多工况工程从布线生成 SPEF，按各工况 NLDM 表传播时钟和数据信号。线网使用同一套标称 RC 参数。[兼容工程与接口](docs/rtl.md)

选择 **8-bit counter**，可离线综合同步计数器、穷举状态转移、交替镜像放置多行单元、生成双电源环与四根电源条，写出分层 GDS。公开示例使用合成单元。本地配置可信工艺适配器后，Agent 可以从同一窗口运行全模块密度填充、DRC、LVS 和 ERC，按报错选择修复方案。逐轮点 **Review** 查看实际受检版图。[使用方法与验证范围](docs/counter.md)

在 **Backend → Standard-cell row** 打开单元行工程，可按配置插入周期阱接触、左右端帽和填充单元，生成带过孔的双层供电轨及密度图形。Agent 分别核验 DRC、LVS 和 ERC。每轮版图可直接进入 Review。[离线示例与实测指南](docs/rows.md)

![合成层次版图、模型选择与远程授权面板](docs/assistant.png)

## 在不同 Agent 之间交接设计

打开 **Backend → Design DB**，可查端口、网络、逻辑引脚、实例、布线与 DRC 标记。同步计数器流程将综合、放置、布线和 GDS 导出分开提交。新 MCP 会话可读取既有版本，宿主可将下一步单独授权给一个执行者。每次写入需要提供匹配的当前版本摘要。[离线示例与模块接口](docs/database.md)

## 打开示例版图

从下载页获取对应平台的 x86-64 压缩包，完整解压后启动程序。在工作台选择 **版图编辑 → Demo** 可载入[演示版图](examples/array-core.gds)。可以拖入 GDS 文件或点击 **打开工程**。点击 **New** 创建空白 TOP 单元，默认每个数据库单位（DBU）为 1 nm。

- **Windows** · 双击 `siliconforge-viewer.exe` 启动桌面版。命令行程序是 `siliconforge.exe`。
- **Linux** · 在 Ubuntu 24.04 或兼容的桌面环境中运行 `./siliconforge-viewer`。需要 OpenGL 和 X11 或 Wayland。文件对话框使用 [XDG Desktop Portal](https://docs.rs/rfd/0.15.4/rfd/)。显示中文建议安装 Noto Sans CJK。

## 选择 AI 接入方式

点击工具栏的 **AI**，选择预设，或通过 **Load profile** 打开可信的 JSON 配置。输入问题后，检查即将使用的模型、目标地址和请求次数，再点击 **Ask**。每次提问都是独立会话。

| 配置 | 基础任务 | 复杂任务 | 示例文件 |
| --- | --- | --- | --- |
| 单个本地模型 | local-small | local-small | [ai.single.json](examples/ai.single.json) |
| Local pair | local-small | local-large | [ai.example.json](examples/ai.example.json) |
| OpenAI | gpt-5.4-mini | gpt-5.4 | [ai.cloud.json](examples/ai.cloud.json) |
| OpenAI + local | local-small | gpt-5.4 | [ai.openai.json](examples/ai.openai.json) |

**用演示版图试一次。** 勾选 **Include cell summary**，提问“这个单元有多少个矩形和路径？”示例单元 ARRAY_CORE 的参考值是 807 个矩形、17 条路径。接着问“分析这些数量能否说明 DRC 通过”，Auto 会把第二个问题交给复杂任务模型。请用原始数据核对模型回答。

| 模式 | 执行方式 |
| --- | --- |
| Single | 指定一个模型，调用一次。 |
| Auto | 根据问题长度和中英文关键词选择一次。短问题默认交给基础模型，命中关键词则转给复杂任务模型。 |
| Basic / Complex | 手动指定基础或复杂任务模型，跳过自动判断。 |
| Discuss | 参与模型先独立回答，后续每轮互相复核上一轮意见，最后由主持模型汇总共识、分歧和待核实事项。展开 **Model replies** 可查看每次回答。 |

**自动几何复核。** 选择 **Discuss** 并勾选 **Include cell summary**。首轮只给模型原始摘要。程序比对各自报告的结构化数值，并从发送时的版图快照重新计算宽高、外框面积和矩形计数。即使首轮一致也独立核验。所有复核模型和主持模型都会收到引擎证据，包括顶层计数与尺寸。`geometry_review` 保留各轮的逐字段比对。漏答或继续报错会保持未解决，估算边界不能用于裁定精确尺寸。自然语言和 DRC/LVS 判断不属于数值复核范围。

带单元摘要的讨论至少执行两轮，配置一轮时也会补齐复核轮。讨论调用次数为 `参与模型数 × 轮数 + 1`。两个模型讨论两轮共 **5 次调用**。纯 OpenAI 配置的 5 次都在云端，混合配置为本地 2 次、云端 3 次。复核时每份上一轮意见最多传递 2000 个字符。任何请求失败都会终止本次讨论，已发送的请求仍可能计费。

### 使用 OpenAI API 和订阅赠送额度

1. 符合条件的 Pro 和 Business 订阅可[领取 API 额度](https://help.openai.com/en/articles/20001626-api-credits-benefit-for-eligible-chatgpt-subscriptions)并关联一个 API 组织。个人 Pro 在 ChatGPT 的“设置 → 账单”中领取，再到 API 平台账单页核对余额。Plus 目前不包含该福利。赠送额度用完后可能继续消耗付费余额。
2. 在已关联的组织中创建[项目 API 密钥](https://platform.openai.com/api-keys)，启动程序前设置环境变量 `OPENAI_API_KEY`。密钥值不要写入配置、命令、截图或 Git。仅登录 ChatGPT 或 Codex 无法代替 API 密钥。
3. 选择 **OpenAI** 或 **OpenAI + local**。勾选本次远程访问授权后即可发送，每次发送后授权自动重置。请按项目实际权限选择模型。模板使用 [GPT-5.4 mini](https://developers.openai.com/api/docs/models/gpt-5.4-mini) 和 [GPT-5.4](https://developers.openai.com/api/docs/models/gpt-5.4)。

在解压目录打开 PowerShell 7，执行以下命令。密钥由隐藏输入框读取，仅在当前终端会话和由它启动的程序中生效。

```powershell
$env:OPENAI_API_KEY = Read-Host -MaskInput "OpenAI API key"
.\siliconforge-viewer.exe --ai-config examples/ai.cloud.json
```

### 本地服务与自定义模型

启动支持非流式 [Chat Completions](https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create) 接口的模型服务。示例默认使用 `127.0.0.1:8081` 的 `local-small` 与 `127.0.0.1:8082` 的 `local-large`。模型权重与推理服务需另行准备，单模型只需一个服务。复制模板为 `ai.json` 后可修改以下设置。

- 每个模型填写别名 `id`、服务端模型名 `model` 和完整地址 `endpoint`。可用 `role` 分配职责，用 `key_env` 指定 `SF_*_KEY` 格式的环境变量名。`OPENAI_API_KEY` 仅允许用于官方 OpenAI 接口。
- 通过 `default`、`basic`、`complex` 指定默认、基础和复杂模型。讨论使用 `participants`（2 至 6 个）、`moderator` 和 `rounds`（1 至 3 轮）。`complex_chars` 默认 240 字符，可用 `complex_keywords` 增加复杂任务关键词。`max_tokens` 和 `timeout_secs` 对每次请求生效。

**数据边界。** 明文 HTTP 仅限数字形式的本机回环地址。其他地址要求 HTTPS 和显式授权。远程连接遵循代理环境变量，回环连接始终直连。问题与讨论意见会发送给选中的服务。可选摘要只含单元名、顶层标志、单位、计数、边界框和验证状态，不附带文件路径、图形明细、标签内容或网表。请使用可信服务并避免在问题中输入保密信息。仅咨询模型时，DRC 和 LVS 状态保持 `NOT_RUN`。

## 命令行

在解压目录运行。Windows 请将 `./siliconforge` 换成 `.\siliconforge.exe`。首条命令仅离线检查配置。需要访问远端时才添加 `--allow-remote`。

```sh
./siliconforge ai check examples/ai.cloud.json
./siliconforge ai examples/ai.single.json single "解释 DBU"
./siliconforge ai examples/ai.example.json auto "统计矩形数量" --layout examples/array-core.gds --cell ARRAY_CORE
./siliconforge ai examples/ai.example.json discuss "复核现有证据" --layout examples/array-core.gds --cell ARRAY_CORE
./siliconforge ai examples/ai.cloud.json single "解释 SREF" --model mini --allow-remote
./siliconforge ai examples/ai.openai.json complex "规划层次检查步骤" --allow-remote
```

模型结果包含选择原因、各次回答、耗时和服务端提供的令牌统计。以下版图命令可离线使用。

```sh
./siliconforge inspect examples/matrix.gds
./siliconforge inspect --details examples/tagged.gds
./siliconforge roundtrip examples/matrix.gds matrix-copy.gds
./siliconforge add-box examples/tagged.gds edited.gds MARK 44 8 -10 -15 50 65
```

`add-box` 参数依次为源文件、新文件、单元名、层号、数据类型、最小 X/Y 和最大 X/Y。坐标使用整数 DBU。摘要中的 local 字段只统计本层，occurrences 包含整个引用子树。指定 `--details` 可查看本地图元。失败时向标准错误输出 JSON 并返回非零退出码。

## 接入 Agent

使用 [MCP 标准输入输出协议](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) 的客户端可启动命令行程序，绑定指定的输入版图。例如在 [Codex](https://developers.openai.com/codex/mcp/) 中注册工具时，请替换为本机绝对路径。

```sh
codex mcp add siliconforge -- /path/to/siliconforge mcp /path/to/examples/array-core.gds
```

- 默认提供 `layout_summary`、`cell_summary`、`preview_box`、`verify_geometry` 和 `review_status`。可让 Agent 在 ARRAY_CORE 中预览新增矩形，对比操作前后的统计。Agent 能看到工具返回的数据，请只接入有权查看该版图信息的宿主。
- 增加 `--output NEW.gds` 可开放 `save_box`。每次操作都从初始快照开始，保存会创建一个新增单个矩形的副本，并拒绝覆盖已有文件。工具参数无法选择文件路径。
- 增加 `--config ai.json` 可开放 `ai_consult`。同时传入 `--allow-remote` 将允许整个服务会话调用远程模型。调用时机和次数由宿主控制。

### 数字后端与直接验证

点击 **Backend → Try routed example**，选输出父目录，再点 **Place, route & write GDS → View routed GDS**。合成例子提供 10 个实例、15 条信号网、38 个端子。换用 **Open project…** 可加载自己的门级网表、LEF、单元 GDS、规则及层映射。**Placement only** 保留仅做布局的入口。

```text
siliconforge implement examples/physical/project.json new-run
siliconforge mcp --project examples/physical/project.json agent-run
siliconforge compare-drc OLD_RUN NEW_RUN
```

Agent 调用 `run_backend` 后即可查看本轮 GDS。对接私有物理工程后，可调用 `pdk_check`、`run_drc`、`run_lvs` 与 `review_status`。**Review → Compare DRC runs…** 对比同一工艺条件下的两次全片检查，分别显示消失、新增和保留的标记。候选豁免只记录待审意见。详见[工程格式、换版验证和受限自动复验](docs/implementation.md)。

点 **Open physical GDS for DRC / LVS…** 选择已有物理 GDS 和匹配的工艺配置，可直接调用已授权的 Calibre，不需要导入 Virtuoso。LVS 还需参考网表。在 **Review** 打开同版运行结果，点击 **Locate DRC markers…** 或高频规则。在侧栏点规则或坐标，自动居中、放大并高亮对应多边形或边。支持筛选规则、跳号、前后切换和重新定位。软件核对输入及报告指纹、顶层和结果总数。含不支持坐标变换的结果库拒绝定位。

### 查看大规模版图与加载 PDK

打开层次化 GDS 后按 **F** 适配全图。程序后台建立空间索引，总览复用重复单元。滚轮以光标为中心缩放，中键或右键拖动平移。**Children** 按单元列出直接子引用和放置次数。**Back** 或 **Backspace** 恢复上个视图。**Solo** 只显示选定图层。

点 **PDK** 或 **Review → PDK & run checks…**，选择受信的 `profile.json` 或其所在目录。也可用 **Layer map…** 直接打开四列 Stream 层表，只核对映射和显示层名。加载验证配置后核对顶层、工艺版本、金属栈和层覆盖情况，指定授权 SSH 主机，选择 **Run DRC**、**Run LVS** 或 **Run both**。全片检查需要预装私有执行器。用 **Choose netlist…** 指定同版、自包含的 CDL 或 SPICE。缺少网表时仍可运行 DRC。完成后从本地记录进入 **Review** 查看报告并记录决定。详见[配置与运行说明](docs/signoff.md)。

### 用 Calibre 检查标准单元并自动复验

在授权的 EDA 主机上准备[私有工艺配置](docs/signoff.md)，用 `pdk-check` 核对输入，或用 `signoff` 运行单元或全片检查。MCP 启动时指定 `--signoff-profile FILE` 可启用 `pdk_check`、`run_drc`、`run_lvs` 和 `run_signoff`。缺少参考网表时不提供 LVS 工具。隔离单元加 `--allow-repair` 后，Agent 才能调用 `repair_and_verify`。程序复查输入与参考版图，只允许在副本中修正一个经授权的金属矩形，再跑 DRC 和 LVS。此功能额外依赖 Python 和已配置许可的 Calibre。

恢复基线后仍可能有违规。用桌面端打开对应的 GDS，在 **Review → Open run…** 中选择 `result.json`，可对照受检、参考、复验三轮结果。界面核对版图和报告的 SHA-256。报告来源、工艺选项、ERC 与最终决定留给人工复核，Agent 无权放行。

### Agent 核查与人工拍板

Agent 指定单元调用 `verify_geometry`，用无参数的 `review_status` 查询 DRC、LVS 和放行阻塞项。启动 MCP 时加 `--layermap FILE` 可开启只读 `check_layers`。只检查层号和类型的数值覆盖，工艺层表不会发给模型。外部 Agent 能读取工具返回值，请只连接有权查看所选设计的宿主。

```sh
./siliconforge verify-geometry examples/array-core.gds ARRAY_CORE
./siliconforge review-status examples/array-core.gds
./siliconforge check-layers examples/array-core.gds /path/to/stream.layermap
```

四列 Stream 映射表依次填写层名、用途、层号、类型。命令行的表路径可用 `-` 从标准输入读取。在桌面端点击 **Review**，分别查看本机 UTF-8 格式的 DRC 和 LVS 文本报告，每份最大 1 MiB。通过运行记录打开并核对哈希的报告每份最大 64 MiB。须人工核对报告归属。选择继续检查或退回修改后可导出复核记录，不包含报告正文，不作为签核放行凭据。切换或编辑设计会清除当前复核状态。

## 版图操作

| 操作 | 使用方法 |
| --- | --- |
| 浏览 | 滚轮缩放，中键或右键拖动平移。H 开启左键平移，F 适配窗口，G 开关网格。 |
| 层次 | 左侧栏筛选单元，V 选择当前层次对象。双击引用或按 Enter 进入子单元。修改子单元会影响所有引用位置。 |
| 图层 | 勾选显示，点击色块改变颜色，点击层号选择绘制层。Solo 隔离当前层，All 恢复显示，+ 设置新层号和数据类型。 |
| 测量与绘制 | R 测量两点距离，Esc 清除。B 点击两个对角点画矩形，Snap 设置 DBU 吸附步长。 |
| 编辑 | 选中后按 M，依次点击参考点和目标点。Delete 删除选中对象。阵列作为一个整体移动或删除。 |
| 撤销与保存 | Ctrl+Z 撤销，Ctrl+Y 或 Ctrl+Shift+Z 重做。Ctrl+S 在内存往返检查后创建新文件。 |

## GDSII 支持范围与限制

读取 GDSII HEADER 值 600 和 5。两种版本均支持末块不足 2048 字节的全零对齐填充。单位要求为正的规范 REAL8，名称为可打印 ASCII。保留时间、单位、层号、数据类型和有序属性对，允许重复属性编号。

- **BOUNDARY** · 单条 XY 闭合轮廓，支持凹多边形和斜边。轴对齐矩形单独存储。未做完整自相交和孔洞拓扑检查。
- **PATH / TEXT** · 路径至少有两个点，保留带符号宽度及 0、1、2、4 型端点。文字保留对齐、变换及无内嵌 NUL 的 ASCII 或有效 UTF-8 内容。
- **SREF / AREF** · 支持相对旋转、X 轴镜像、正等比缩放和平移。嵌套和斜向阵列保留原始端点，行列数为 1 至 32767。

输出可能重排记录并规范矩形顶点。绝对变换标志、ELFLAGS、PLEX、BOX、NODE、分段 XY 和其他尾随数据等不受支持。文字、路径拐角和斜边显示可能近似。估算边界带有 `bbox_estimated` 标记。达到遍历上限会提示预览不完整，保存仍使用完整设计。整份快照方式适合中小样例。大版图按缩放级别切换总览和局部矢量绘制。总览会合并亚像素形状。Calibre 接入支持隔离单元、层次模块和私有全片流程。隔离单元可回退单矩形修改，授权的层次模块可按实际报告试验制造网格和供电端口修正。尚未实现通用 RTL 综合、时钟树、全芯片电源网生成、时序收敛和 OASIS。

## 编译与验证

使用稳定版 Rust 和本机链接器。Windows 可安装 MSVC C++ 构建工具。Ubuntu 请安装[构建流程](https://github.com/jianshengchuanchaun/SiliconForge/blob/main/.github/workflows/desktop.yml)中的开发包，包括 `libssl-dev` 和 `pkg-config`。

```sh
cargo build --workspace --release --locked
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --locked
python -B scripts/verify_backend.py
python -B scripts/verify_signoff.py
python -B -m unittest discover -s scripts -p "test_sf_*.py"
python scripts/verify_ai.py
python -m pip install klayout==0.30.14
python scripts/verify_klayout.py
```

Python 3.12 的 AI 验证仅使用本机回环测试服务。独立 KLayout 检查比较五份合成版图和一次编辑。详见[架构](ARCHITECTURE.md)、[验证记录](VALIDATION.md)和[路线图](ROADMAP.md)。源代码及原创示例采用 [MIT 许可证](LICENSE)，第三方工具、模型和库保留各自的许可条款。
