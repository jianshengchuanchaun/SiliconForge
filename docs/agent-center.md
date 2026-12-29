# Agent 中心 / Agent Center · v0.23.1

从 **工作台 → Agent 中心** 进入。第一次可直接使用随安装包提供的公开计数器。无需 API 密钥或 Codex 账号即可在本地运行。

Open **工作台 → Agent 中心**. Start with the public counter in the desktop package. The local flow requires neither an API key nor a Codex account.

## 工程对话 / Project chat

选择当前工程，在左侧打开 **Agent 中心**。在任一工作区点击工具条上的 **Agent** 或按 **Ctrl+J**。右栏可收起，也可点“展开”回到完整对话。Enter 发送，Shift+Enter 换行。“新对话”清空当前会话。对话只在本次应用内存中保留最近 40 轮，切换工程会清空问题、草稿和等待中的结果。不会取消已经单独提交的任务。

Choose a project and open **Agent 中心**. Toggle the dock in a tool with **Agent** or **Ctrl+J**. Press Enter to send or Shift+Enter for a newline. The dock and full page share up to 40 in-memory turns. Changing projects clears the conversation and pending answers. Submitted jobs continue independently.

**紧凑版图窗口**　多个右栏放不下时，可在画布上方切换 **Agent 对话**、**AI 讨论** 和 **DRC 定位**。按 Ctrl+J 可从其他标签回到对话并继续编辑草稿。输入法选词期间，按 Enter 确认候选词，再按一次才发送。按 Esc 先取消候选，保留正在绘制的图形。

**Compact layout windows**　Use the tabs above the canvas to switch between project chat, AI discussion and DRC locations when the panes cannot fit side by side. Ctrl+J returns to the chat draft. During composition, Enter commits the candidate. Press Enter again to send. Esc dismisses the candidate without cancelling a drawing gesture.

**切换工程和版图**　在版图编辑器中手动新建、重新打开版图或另存副本后，原对话和待确认的步骤会清空。即使文件同名，Studio 也会核对清单中已有的 GDS 摘要。若浮窗中的 RTL 工程或设计库与当前工程不一致，请先关闭浮窗或在工作台选择对应工程。等待期间切换到 Agent 中心或连接管理会取消原请求。工程读写期间保留同一工程的未发送文字，完成后请再次确认发送。

**Project and layout changes**　Creating, reopening or saving a layout copy in the editor resets the conversation. Studio checks any pinned GDS digest before reusing a project. If a floating RTL or database window points elsewhere, close the window or select its project in the workbench. Opening Agent Center or connection settings cancels a pending request. While the same project is busy, unsent text stays in the composer for you to send later.

**重新读取工程**　要查看某次运行的版图、时序与报告，请在“最近工程”中打开对应条目。直接打开 `project.json` 只加载输入，避免把同一份 RTL 的其他运行当作当前结果。单击已选中的行保留对话。双击重开或点击数字工具中的“刷新”会清除原对话记录、待执行的步骤和未提交的计划。刷新保留输入框中尚未发送的文字，重开工程会清空输入框。若工程或修订与绑定的快照不符，请核对版本。外部编辑后需手动刷新。

**Reload a project**　Open a specific run from Recent Projects to inspect its layout, timing and reports. Opening `project.json` directly loads the inputs alone. Selecting the current row again keeps the chat. Reopening or refreshing a digital workspace clears old messages, pending steps and unsubmitted plans. Refresh keeps unsent text, while reopening clears the composer. Studio checks the project and revision against any saved pins during loading. Refresh after editing files externally.

**取消与授权**　通过对话打开版图时，点击“取消载入”可留在原页面。后台读取可能继续到结束，返回的结果会被丢弃。手动切换工具或任务页签后，需要重新发起逐步查看。离开任务编排会取消本轮 API 复核勾选。“新对话”会撤销未提交的计划预览，保留任务表单中的文字及已提交的任务。

**Cancel and approval**　Choose **取消载入** while chat loads a layout to stay on the current page. The reader may finish in the background. Studio discards its result. Switching tools or task tabs manually ends guided inspection. Leaving the planner clears its API review checkbox. **新对话** discards the unsubmitted preview and keeps the task text and submitted jobs.

**问句和指令**　“打开验证管理器？”会保留原页面。要切换页面，请直接说“打开验证管理器”。“请问关闭网格？”只查看状态，“关闭网格”才执行关闭。按名字查找后要切换工具，请把两步分行输入。带有“如果……就……”的搜索需要先明确条件和动作。

**Questions and commands**　“Open verification manager?” keeps the current page. Use “Open verification manager” to switch views. “Grid off?” reports the grid state, while “Grid off” disables it. Put a search and a navigation request on separate lines.

**中文输入与快捷键**　选词期间按 Enter 只确认候选，确认后再按一次 Enter 发送。收起右栏会丢弃未确认的拼音，保留已输入的文字。按住 Ctrl+J 只开关一次。按 ↑ 恢复多行问题后，输入框自动显示末行。

**Input and shortcuts**　While composing text, use Enter to confirm the candidate and press Enter again to send. Closing the dock keeps committed text. Holding Ctrl+J toggles the dock once. When you recall a multiline question with ↑, the editor scrolls to the last line.

**逐步查看**　可输入「先检查 RTL 语法，然后对比填充前后时序，再查看验证摘要」，或用 Shift+Enter 分行。每组 2 至 6 步。先核对整组动作，点“下一步”或输入“继续”仅执行当前一步。取消、失败、切换工程、手动切换工具或发送新问题都会结束剩余步骤。语法检查通过只表示支持的 Verilog 子集可解析。写入、暂停、修改参数和执行任务不属于这组查看动作。空输入框按 ↑ 可编辑上一条，超过 512 字符时不能发送。

**Guided inspection**　Enter two to six supported view commands on separate lines, for example `check syntax`, `compare pre-fill and post-fill timing` and `open verification manager`. Review the list and confirm each step with **下一步**. Cancel, failure, a manual context change or a new question ends the sequence. An empty composer accepts ↑ to recall the last request. The send limit is 512 characters.

「看看网格」只报告当前状态，「打开网格」才会开启网格。搜索后要查看其他工具时，使用「查找 U_TOP/clk，然后打开版图」或分行输入。省略分隔符会导致标识符与动作难以区分，遇到歧义会提示分行。

A grid status question keeps the current setting. Use `grid on` or `grid off` to change it. Put a search and a subsequent action on separate lines to keep the identifier intact.

| 工作区 / View | 可直接输入 / Try | 结果 / Effect |
|---|---|---|
| RTL | 检查 RTL 语法 · 跳到第 10 行 · 查找模块 top | 检查当前草稿或定位源码 / Check the draft or navigate |
| 综合、布局、时钟树、布线 | 查看当前模块 · 查找 clk | 读取当前数据或筛选对象 / Inspect the view or filter objects |
| STA | 查看填充后 -40 °C 的 Hold 关键路径 · 换成 Setup | 切换报告与路径，温度需唯一 / Select a stage, a unique corner and a path |
| 验证管理器 | 查看验证摘要 · 定位最近修复记录的版图 · 定位最近修复记录的 RTL | 读取已核验记录并使用现有链接 / Follow a validated report link |
| 版图 | 独显图层 2/0 · 显示所有图层 · 放大版图 · 适配窗口 | 操作当前视图 / Change the view |
| 设计库、复核 | 查找 net:clk · 查找 RULE_NAME | 用完整对象 ID 或已加载的规则名定位 / Find an object or a loaded rule |
| 自动修复与收敛 | 候选数设为 3 | 在空闲时修改候选上限 / Set the search budget while idle |
| 全局 | 打开验证管理器 · 查看工程概况 · 查看任务状态 · 暂停任务 | 导航、查看记录或申请阶段暂停 / Navigate, inspect or pause |
| 实现流程 | 从 RTL 到 GDS | 生成预览，需在“任务编排”单独确认 / Preview only, approve in Tasks |

**核对验证摘要**　输入「查看验证摘要」。Studio 会在载入工程时检查本地保存的受检 GDS、参考网表和检查报告，复核联合验证中声称通过的逻辑及物理检查。若报告显示受检版图与填充前时序版图不同，请分别核对两个阶段的结果。某项检查通过仍可能有未执行的规则。更换报告文件后请重新载入工程。

**Verification summary**　Ask for the verification summary. Studio checks archived layout, netlist and report files on load. It checks positive logic and physical verdicts against their underlying counts. Check the coverage warning and whether the tested GDS differs from the pre-fill layout. Reload the project after replacing files.

**从验证记录定位版图**　输入「定位最近修复记录的版图」。Studio 核对版图摘要、顶层、技术文件的 DBU 单位和目标范围，再放大到对应位置。高亮框出现后，对话会显示对象名称与两角坐标。若正在绘图，先完成当前操作。若在查看 DRC 标记，先关闭标记面板。需要清除高亮时，点击画布或在画布有焦点时按 Esc。

**Locate a repair**　Ask for the layout location of the latest repair. Studio checks the layout digest, top cell, units and bounds. The reply includes the object name and DBU coordinates once the highlight is drawn. Finish any drawing operation and close the DRC marker panel first. Click the canvas or press Esc with the canvas focused to clear the highlight.

**核对时序**　输入「比较填充前后 -40 ℃ 的 Hold 裕量」会将对比表切换到匹配的工况。省略温度时沿用时序页选中行，选中“综合最差值”则逐工况比较，避免把不同工况的极值相减。变化量为填充后减填充前。输入「查看填充后 -40 °C 的 Hold 关键路径」可跳到路径表。若温度重复，请在工况表选中目标行并省略温度。工程估算不代表签核。

**Timing**　Try `compare pre-fill and post-fill hold at -40 °C`. A unique temperature selects the matching row in the timing view. With no temperature, the comparison follows the selected row or compares all matching corners individually. Changes are post-fill minus pre-fill. The worst path can change. These estimates do not establish signoff.

默认由本机命令解析器执行支持的表达。需要更多问法时，进入 **连接管理 → 本地 Qwen → 启动 GGUF 模型 → 启动并测试**，回到对话，在输入框左下角选择 **本地 Agent ＋ Qwen**。只有本地语法未识别的输入才交给这个由 Studio 启动的模型。输入限 512 字符，仅附带当前工具类型，不附加文件、工程数据或聊天记录。请勿输入密钥。本地模型可以为查看工具选择单个预定义动作。Studio 会再核对原问题中的操作和目标。例如请求保持时间路径时，模型若建议打开建立时间路径，当前视图会保持不变。含有无法识别的限定词时需要换一种说法，普通说明只作文本显示。模型断开或工具变化会使未完成的推理失效。

The built-in parser handles supported commands. For other phrasing, start a managed GGUF model from Connections, return to chat and select **本地 Agent ＋ Qwen** in the composer. Only unmatched requests go to that local process. Each contains up to 512 characters and the view type, without attached project files, design data or chat history. Keep secrets out of prompts. Studio checks each proposed view operation against the original request. A Setup reply to a Hold request leaves the view unchanged. Unrecognized qualifiers require clarification. Other answers are displayed as text. API reviewers and Codex stage execution remain separate from chat.

## 先跑一个工程 / First run

1. **连接管理**　未连接 Codex 时默认使用原生主控。使用 Codex 时先选择可信的可执行文件并测试连接。Qwen 和 API 复核可按需启用。
2. **任务编排**　选择安装目录中的 `examples/rtl/counter32/project.json`，将输出放到工程目录外。输入 `从 RTL 跑到 GDS，执行 STA 和联合验证，32 周期`。检查计划、参与者和目标阶段后再启动。
3. **运行记录**　逐项查看阶段和验证结果。打开 **验证管理器** 复核波形、等价证明和时序，物理检查须单独授权。

1. **连接管理 / Connections** — The local controller is the default. For Codex, select and test a trusted executable first. Qwen and API review are optional.
2. **任务编排 / Tasks** — Select `examples/rtl/counter32/project.json` in the installed package and an output location outside the source project. Enter `RTL to GDS, run STA and verification for 32 cycles`. Check the planned stages, participants and target before starting.
3. **运行记录 / Run history** — Inspect each stage. Open **验证管理器 / Verification Manager** for waveforms, proofs and timing. Physical checks need separate authorization.

联合验证需要已配置时序的工程和本机验证依赖。参见[安装说明](logic.md)和[联合验证手册](verification.md)。示例路径以解压后的完整安装包为准。

The suite requires a timed project and the [local verification dependencies](logic.md). See the [verification guide](verification.md). Example paths refer to the extracted desktop package.

## 连接和数据范围 / Connections and data boundaries

| 角色 / Role | 设置 / Setup | 数据与权限 / Data and authority |
|---|---|---|
| 原生主控 / Native | 使用内置执行器 / Use the built-in executor | 按计划在本机执行各阶段 / Executes the selected local stages |
| Codex 主控 / Codex | 选择本地 `codex.exe` 或 `codex`。需 Python 3 和支持 App Server 的 Codex CLI / Select a local Codex CLI with App Server support and install Python 3 | 临时独立配置，通过本机 MCP 调用工具。无需登录，逐步推理可使用本机托管模型 / Uses local MCP tools in an isolated temporary profile. No login required. Optional local inference |
| Qwen 复核 / Qwen reviewer | 可填写现有服务的完整地址和模型名，或选择可信的 `llama-server` 与 GGUF / Enter an existing endpoint and model name, or select a trusted llama-server executable and GGUF file | 仅数字回环地址，例如 `http://127.0.0.1:8081/v1/chat/completions`。托管服务使用临时令牌，释放时停止 / Numeric loopback only. The managed server uses an ephemeral token and stops when released |
| API 复核 / API reviewer | 填写模型名、会话密钥及完整 Chat Completions 地址，例如 `https://api.openai.com/v1/chat/completions` / Enter a model ID, session key and full Chat Completions URL | 远程仅 HTTPS，禁用重定向。密钥仅留在会话内，调用远端逐次授权 / Remote HTTPS only, redirects disabled. Session-only key and per-request approval |

**连接测试**　Codex 使用临时公开示例检查 `design_status`、`list_modules`、`query_object` 和 `diff_revision` 四个只读工具。模型连接测试发送固定短问题，可能计费。不要在任务、模型名、地址或命令中填写密钥。使用自管回环服务时，请自行确认它不会转发数据。

**Connection tests** — Codex checks the four read-only tools listed above with a temporary public sample. Model tests send a fixed short question and may incur a charge. Keep credentials out of tasks, model IDs, URLs and commands. Verify that any independently managed loopback service stays local.

**执行与复核**　Studio 在本机解析原句。选择 Codex 后，Studio 每个实现阶段只授予一次 `run_module`，并核对 `expected_head` 和新版本的父摘要。`model_turns=0` 代表通过 Codex App Server 调用本地工具。工程初始化、修复和验证仍由 Studio 在本机执行。写入中断时先检查已有版本，不要盲目重试。

**Execution and review** — Studio parses the original task locally. For each implementation stage, Studio gives Codex one `run_module` grant, checks `expected_head` and validates the new revision against its parent. `model_turns=0` denotes local tool execution through Codex App Server. Studio handles initialization, repair and verification locally. Check the latest revision before retrying an interrupted write.

**逐阶段本机推理**　在连接管理同时连接 Codex 和 **启动 GGUF 模型** 的 Qwen3.5-4B。使用与模型匹配的别名 `Qwen3.5-4B`，选择支持 Responses 的 llama-server，以及支持隔离执行和 App Server 的 Codex CLI。命令行同时提供 `--codex`、`--qwen-server`、`--qwen-weights` 也启用这一模式。每个决策单独启动一次受限的 Codex 会话。只向托管模型发送固定的阶段状态及候选动作。它只能返回该动作或 `STOP`。工具调用和模型决策分别记录，`agent-run.json` 的 `model_turns` 只统计带回执的 Codex 模型回合，独立投票另计。外接回环服务仅参与计划复核。

**Local stage decisions** — Connect Codex and start the Qwen3.5-4B GGUF in Studio with its default alias. This needs a llama-server with Responses support and a Codex CLI with isolated execution and App Server. Supplying all three executable and model options in the CLI enables the same mode. Each isolated Codex turn can approve only the named step or stop. The broker forwards a fixed stage question to the managed loopback model. Tool calls, plan votes and model turns are recorded separately. A separately managed endpoint can review the plan only.

选择多个复核者时，每个复核者独立收到同一份标准化计划，内容限于目标阶段、联合验证周期、修复方式和物理检查是否需另行授权。原句、路径、PDK、版图、网表、日志及其他模型的回答不会附在投票请求中。每个已启用的复核者都须明确返回 `APPROVE`。`HOLD`、无法识别的回复或连接失败都会阻止本次执行。投票不能授权任意命令或设计放行。

Each selected reviewer independently receives the same standardized ballot containing the target, verification cycles, repair mode and separate physical approval flag. The ballot omits the original request, paths, PDK, layout, netlist, logs and other replies. All selected reviewers must explicitly approve. A hold, malformed reply or failed connection stops the run. Votes cannot authorize arbitrary commands or design release.

## 自然语言 / Supported instructions

使用一行中英文描述任务，文件、工具和主控通过界面或选项指定。原句提到 Codex 时也要实际选择 Codex 主控。先预览计划。未识别的条件和互相冲突的阶段限制会被拒绝。联合验证需要执行到 STA，默认 32 周期，允许 1 至 4096 周期。只要求全流程时，是否执行 STA 取决于工程约束。

Describe the task in a single English or Chinese line. Choose files, tools and controller separately. If the sentence mentions Codex, select Codex as controller too. Preview the plan. Unsupported conditions and conflicting stage limits are rejected. The suite targets STA and defaults to 32 cycles, with a range of 1–4096. A full implementation runs STA when configured.

| 中文示例 | English example | 计划 / Plan |
|---|---|---|
| 只跑到布局 | Placement only | `place` |
| 从 RTL 到布局布线 | Run synthesis, placement and routing | `route` |
| 从 RTL 到 GDS | RTL to GDS | `stream` |
| 从 RTL 跑到 GDS，执行 STA 和联合验证，512 周期 | RTL to GDS, run STA and verification for 512 cycles | `sta` + `verify` |
| 演练缺失过孔并修复 | Inject a missing via and repair it on a copy | `missing-via` |
| 对照可信库修复 | Repair against the trusted reference | `reference` |
| 执行全流程并跑 DRC LVS ERC | Run the full flow with DRC/LVS/ERC | 请求单独授权 / Request separate approval |

## 命令行 / CLI

在安装目录下使用 PowerShell。每次运行请使用新的输出目录。`agent plan` 仅预览本地计划和投票内容。下面的示例不调用云端模型。

Run PowerShell from the installation directory with a fresh output directory per run. `agent plan` previews the plan and ballot locally. These examples make no cloud model calls.

```powershell
$sf = (Resolve-Path .\siliconforge.exe).Path
$task = "RTL to GDS, run STA and verification for 32 cycles"
& $sf agent plan $task
& $sf agent run .\examples\rtl\counter32\project.json .\counter-run $task
```

如已安装 Codex CLI，可测试连接并通过 MCP 执行。可选的 `--qwen-server` 和 `--qwen-weights` 必须成对传入，分别指定本机推理程序和 GGUF 文件的绝对路径。CLI 的托管 Qwen 别名为 `Qwen3.5-4B`。API 密钥只在界面中输入。

With a local Codex CLI, probe its connection and run through MCP. To add a managed Qwen reviewer, supply both `--qwen-server` and `--qwen-weights` with absolute paths to the local executable and GGUF. The CLI uses the alias `Qwen3.5-4B`. Enter API keys only in the GUI.

```powershell
$codex = (Get-Command codex.exe -CommandType Application).Source
& $sf agent probe $codex
& $sf agent run .\examples\rtl\counter32\project.json .\codex-run $task --codex $codex
```

## 修复与证据 / Repairs and evidence

**演练**　显式要求注入或演练，且每次只选一种故障。支持 `wrong-gate`、`swap-outputs` 和 `missing-via`。在隔离副本上注错、定位、修改和复验，原设计库保留。下面先生成公开故障样例，再演示如何将已有故障库和同源可信库分开传入。

**Drills** — Explicitly request injection or a drill and name one fault. The three supported cases are listed above. Injection, localization, repair and rechecks use separate copies. The first command creates a public challenge. The second passes that existing candidate and the correct reference separately.

```powershell
& $sf agent run .\examples\rtl\alu8\project.json .\drill "Inject a missing via and repair it on a copy"
$candidate = ".\drill\diagnostic-missing-via\diagnosis\faulty"
& $sf agent run $candidate .\recovery "Repair against the trusted reference" --reference .\drill\db
```

**已有故障**　选择原生主控、待修设计库和同源可信设计库。不要与 `--codex` 同用。要求前序检查点完全一致，差异可唯一识别和恢复。新副本须重新证明等价、重出 GDS、核对参考摘要并通过 STA。无法唯一修复时保留诊断证据。每个修复副本的物理检查须重新授权。演练并要求联合验证时，`suite` 记录原库结果，`repaired_suite` 记录修复副本结果。对照可信库修复后，`suite` 对应修复副本。

**Existing faults** — Use the native controller and omit `--codex`. Supply a candidate and a known-good database with identical predecessor checkpoints. Only uniquely identifiable, reversible changes are supported. The repaired copy must pass reproof, stream-out, GDS digest comparison and STA. Inspect retained evidence when a repair stops. Each repaired copy needs separate physical verification. A drill with verification records the baseline in `suite` and the repaired branch in `repaired_suite`. A trusted-reference repair with verification records the repaired branch in `suite`.

| 文件 / File | 用途 / Purpose |
|---|---|
| `plan.json` | 标准化计划、输入摘要与主控 / Normalized plan, input digest and controller |
| `events.jsonl` | 阶段进度、回执与版本 / Stage progress, receipts and revisions |
| `agent-run.json` | 完成时的汇总、复核票与放行限制 / Completed run summary, votes and release limits |
| `verification-suite/manifest.json` | 联合验证明细，位于受测数据库目录的同级 / Suite evidence beside the tested database |
| `diagnostic-*/manifest.json` | 故障、定位与修复前后结果 / Fault, locations and before/after evidence |

`LOCAL_COMPLETE` 仅表示所选本机流程完成。上面的计数器样例逻辑和 STA 均通过，因尚未运行物理验证，`suite.status` 仍为 `INCONCLUSIVE`。`AWAITING_PHYSICAL` 表示需单独提交物理检查。`INCONCLUSIVE` 和 `FAILED` 均需复核。中断时可能只有计划和部分事件。检查各阶段回执以及 `physical`、`human_approval`、`release_allowed` 字段，再决定下一步。

`LOCAL_COMPLETE` covers only the requested local work. The counter example can pass logic and STA while `suite.status` stays `INCONCLUSIVE` pending physical verification. `AWAITING_PHYSICAL` requires separate submission. Review `INCONCLUSIVE` and `FAILED` results. Interrupted jobs can have only a plan and partial events. Inspect individual receipts and the physical, approval and release fields before proceeding.

<a id="v0240"></a>
## v0.24.0 从时序路径到 Hold ECO

打开已绑定受检 GDS、r6 验证修订和填充后时序的工程。在本地 Agent 中依次尝试以下指令。

1. 查看填充后最差的 Hold 关键路径
2. 把刚才这条 Hold 路径在版图上高亮
3. 查看这条路径的节点
4. 定位第 8 个节点
5. 恢复整条高亮
6. 生成三个 Hold ECO 方案

节点从 1 开始编号，版图显示选定网络及其扇出。可单独定位路径起点、终点，或指定 Setup。重新打开工程或新建会话后，先查询路径再追问。时序请求使用本地受限的意图解析，程序不会将设计或工艺库发送给模型。

**自动修复与收敛** 使用 80 ps 作为桌面目标。只读预览计算增线数量及长度。选择新输出目录后可写入三个未验证副本。完整复验需要操作者选择可信的本地适配器并授权该轮的三个物理任务。复验会从当前原版重新生成三份独立副本。切勿把模型返回的脚本作为适配器。结果目录可用「复核已有结果」再次打开，亦可从命令行搭配已选工程传入 `--studio-hold-results DIR`。复核使用独立的本地重提取，可能需要数分钟，不重新提交外部任务。

### CLI

以下命令中 TRIAL 为基准运行目录，DB 为其 db 子目录。REV 和 GDS_HASH 来自相同快照的修订清单和当前阶段的 GDS。适配器由操作者提供并用文件 SHA-256 绑定。只读查询不需要适配器。

```text
siliconforge db path-trace DB REV GDS_HASH post hold
siliconforge db preview-hold DB 80
siliconforge db plan-hold DB NEW_PLAN 80
siliconforge feedback hold TRIAL NEW_RUN 80 ADAPTER.py SHA256 --authorize-verify
siliconforge feedback hold-review TRIAL NEW_RUN
```

默认逐个执行。适配器与检查机能承受并发时可指定 `--jobs 2` 或 `--jobs 3`。计划文件放在 designs 目录，三份结果位于 a、b、c 各自的 trial-1 目录。程序复读原始物理检查报告并从受检几何生成填充后工程估算。通过判据包括所有原工况的最差 Hold 不低于目标、比原版改善、Setup 非负、无新增违例、无越界查表以及已执行 DRC、LVS、ERC 全部通过。以未舍入数值比较。缺少候选或证据时不推荐。对已执行检查通过但仍有未覆盖规则的设计，需在发布前另行核对。

### 适用范围

限定于具备完整时序库、填充与验证证据的面板式全局布线工程，旧版命令只生成同一种金属负载调整的三档方案。通过增加数据网主干端部长度引入额外负载，轨道重新分配也可能改变其他网络。三档预留量仅用于探索，不能替代重新提取。需要另行验证耦合电容、信号完整性、天线、功耗和签核时序。原始芯片、PDK、主机配置及运行目录不随程序发布。

<a id="v0250"></a>
## v0.25.0 多策略 ECO 与版图差异

进入带有填充及验证证据的面板布线工程。打开「自动修复」，选择「多策略 · MCMM」。在右侧对话中输入「预览多策略 ECO」。预览只读，界面上另外提供新建副本和经授权运行的入口。旧版 80 ps 命令及结果仍可使用。只有适用的工程才能创建完整的三个策略，若没有合适的上游单扇出网络或可换型的同逻辑单元，预览会说明原因。

| 副本 | 优化动作 | 需要复核 |
| --- | --- | --- |
| A | 按末级数据端点的缺口增加金属负载 | 新增走线和通道需求 |
| B | 在末级和单扇出前级间分摊负载 | 前级时序及实际位移 |
| C | 对允许的实例减小同逻辑门驱动并调整走线 | 连接、逻辑等效、扇出负载和转换时间 |

规划器检查每个通道的最大并行线数，在可用边界内选择增线方向，必要时成对增加行。重新布局布线可能影响计划外的网络。进入结果目录后输入「查看 ECO 排名」，按行查看各工况，再输入「查看方案 B 的版图差异」。差异视图可筛选网络、逻辑实例、单元换型与辅助位置，点击条目定位。标记对应受检工程的顶层布线矩形、过孔与单元占位。单元内部图形、文字和另行添加的密度填充不在此视图内。两侧必须匹配各自修订与受检 GDS 摘要。

```text
siliconforge db preview-eco VERIFIED_DB 100
siliconforge db plan-eco VERIFIED_DB NEW_PLAN 100
siliconforge feedback eco TRIAL NEW_RUN 100 OPERATOR.py SHA256 --authorize-verify --jobs 3
siliconforge feedback hold-review TRIAL NEW_RUN
siliconforge db mcmm VERIFIED_DB 100 1.8
siliconforge db mcmm VERIFIED_DB 100 1.8 ALTERNATE.sdc SHA256
siliconforge db layout-diff BASE_DB BASE_HEAD BASE_GDS_SHA256 NEW_DB NEW_HEAD NEW_GDS_SHA256
```

完整运行在新目录中生成计划并提交独立任务。核验会在临时目录重复生成计划，复核项目摘要、连接和物理报告，重新提取标称 RC，核对原模式的 SPEF 和时序，再独立分析周期缩短 50 ps 的压力模式。每个库角均覆盖两个约束模式。压力模式用于敏感度分析，不能代表扫描测试。可另行提供第二份真实 SDC。见[外部寄生提取与 SPEF 回标](extractor.md)。

默认目标为 Hold ≥ 100 ps、Setup ≥ 1.8 ns。按整数面积分别要求版图边界和有源单元面积增长 ≤ 1%。逐场景比较未舍入值，拒绝缺失端点、超限、查表越界和物理检查回退。三份证据齐全后，仅列出达标方案，依次按最低 Hold、最低 Setup 从高到低，再按面积增长、总电容和方案编号升序排列。工程估算、未执行的规则、金属堆栈和签核时序仍需单独确认。工具不替用户批准、覆盖原工程或应用豁免。
