# SiliconForge

[English](README.md) · **简体中文** &nbsp; | &nbsp; [下载](https://github.com/jianshengchuanchaun/SiliconForge/releases/latest) · [构建记录](https://github.com/jianshengchuanchaun/SiliconForge/actions/workflows/desktop.yml) · [命令参考](commands.json) · [验证记录](VALIDATION.md) · [MIT](LICENSE)

**用 Rust 开发的 AI 原生 GDSII 版图查看与编辑工具，支持 Windows 和 Linux。** 你可以浏览层次、测量几何尺寸并另存修改，也可以向单个模型提问，让多个模型互相复核，或通过 MCP 接入外部 Agent。基础版图功能可离线使用，无需模型、Python 或许可证服务器。

![合成层次版图、模型选择与远程授权面板](docs/assistant.png)

## 打开示例版图

从下载页获取对应平台的 x86-64 压缩包，完整解压后启动程序。首次打开会自动载入[演示版图](examples/array-core.gds)。可以拖入 GDS 文件或点击 **Open**。点击 **New** 创建空白 TOP 单元，默认每个数据库单位（DBU）为 1 nm。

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

讨论调用次数为 `参与模型数 × 轮数 + 1`。两个模型讨论两轮共 **5 次调用**。纯 OpenAI 配置的 5 次都在云端，混合配置为本地 2 次、云端 3 次。复核时每份上一轮意见最多传递 2000 个字符。任何请求失败都会终止本次讨论，已发送的请求仍可能计费。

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

**数据边界。** 明文 HTTP 仅限数字形式的本机回环地址。其他地址要求 HTTPS 和显式授权。远程连接遵循代理环境变量，回环连接始终直连。问题与讨论意见会发送给选中的服务。可选摘要只含单元名、顶层标志、单位、计数、边界框和验证状态，不附带文件路径、图形明细、标签内容或网表。请使用可信服务并避免在问题中输入保密信息。模型只能提供建议，DRC 和 LVS 状态保持 `NOT_RUN`。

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

- 默认只提供 `layout_summary`、`cell_summary` 和 `preview_box`。可让 Agent 在 ARRAY_CORE 中预览新增矩形，对比操作前后的统计。Agent 能看到工具返回的数据，请只接入有权查看该版图信息的宿主。
- 增加 `--output NEW.gds` 可开放 `save_box`。每次操作都从初始快照开始，保存会创建一个新增单个矩形的副本，并拒绝覆盖已有文件。工具参数无法选择文件路径。
- 增加 `--config ai.json` 可开放 `ai_consult`。同时传入 `--allow-remote` 将允许整个服务会话调用远程模型。调用时机和次数由宿主控制。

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

读取 v600，单位要求为正的规范 REAL8，名称为可打印 ASCII。保留时间、单位、层号、数据类型和有序属性对，允许重复属性编号。

- **BOUNDARY** · 单条 XY 闭合轮廓，支持凹多边形和斜边。轴对齐矩形单独存储。未做完整自相交和孔洞拓扑检查。
- **PATH / TEXT** · 路径至少有两个点，保留带符号宽度及 0、1、2、4 型端点。文字保留对齐、变换及无内嵌 NUL 的 ASCII 或有效 UTF-8 内容。
- **SREF / AREF** · 支持相对旋转、X 轴镜像、正等比缩放和平移。嵌套和斜向阵列保留原始端点，行列数为 1 至 32767。

输出可能重排记录并规范矩形顶点。绝对变换标志、ELFLAGS、PLEX、BOX、NODE、分段 XY 和尾部填充等不受支持。文字、路径拐角和斜边显示可能近似。估算边界带有 `bbox_estimated` 标记。达到遍历上限会提示预览不完整，保存仍使用完整设计。整份快照方式适合中小样例。未验证商业全芯片兼容性，尚未实现 OASIS、DRC 或 LVS。

## 编译与验证

使用稳定版 Rust 和本机链接器。Windows 可安装 MSVC C++ 构建工具。Ubuntu 请安装[构建流程](https://github.com/jianshengchuanchaun/SiliconForge/blob/main/.github/workflows/desktop.yml)中的开发包，包括 `libssl-dev` 和 `pkg-config`。

```sh
cargo build --workspace --release --locked
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build -p sf-cli --locked
python scripts/verify_ai.py
python -m pip install klayout==0.30.14
python scripts/verify_klayout.py
```

Python 3.12 的 AI 验证仅使用本机回环测试服务。独立 KLayout 检查比较五份合成版图和一次编辑。详见[架构](ARCHITECTURE.md)、[验证记录](VALIDATION.md)和[路线图](ROADMAP.md)。源代码及原创示例采用 [MIT 许可证](LICENSE)，第三方工具、模型和库保留各自的许可条款。
