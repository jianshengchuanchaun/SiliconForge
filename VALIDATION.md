# SiliconForge Studio v0.25.0 回归

## 多策略 ECO、MCMM 与版图对比

Windows 离线 Rust 工作区回归通过 544 项，默认跳过 32 项。Python 离线回归运行 281 项，其中通过 265 项、跳过 16 项。项目回放另行指定本地数据库，工程、PDK 和执行回执均不包含在发行包中。

```text
cargo fmt --all --check
cargo check --locked --offline --workspace
cargo build --locked --offline --workspace
cargo clippy --locked --offline --workspace --all-targets -- -D warnings
cargo test --locked --offline --workspace
cargo build --locked --offline --release --workspace
python -B -m unittest discover -s scripts -p "test_sf_*.py"
```

- 在基准工程回放原始 SDC 与周期压力测试，复核原始时序与寄生数据摘要。单独提供第二份 SDC，检查模式去重与约束变化。场景绑定相同受检版图，默认共用标称 RC。
- 对比原始数据库与三个独立副本，重新生成计划并核对逐实例连接、单元换型、版图边界和有源面积。负例覆盖缺少或重复场景、超限、单点违例、端点数量异常、策略降级和连接变化。
- 顶层差异按网络、实例和辅助位置比较。检查网格、变换、过孔、归并与窗口筛选。填充图形和单元内部图形需另做独立几何复核。
- 外部提取单独校验源网表、LVS、层次绑定、回执、RC 工况与 SPEF。负电阻、耦合项冲突和缺失角不能自动通过。一个本地小模块确实取得外部 SPEF，存在需人工复核的异常，未回标。大核容量预检未通过。外部多角时序和签核仍待验证。

工程操作见[多策略流程](docs/agent-center.md#v0250)及[外部提取](docs/extractor.md)。所有推荐保留人工审批，不能据此直接发布。

## v0.24.0 回归

### 路径追踪与金属负载 ECO

使用 Rust 工作区测试、合成反例和限定的本地工程回放。此次 Windows 离线工作区回归 522 项通过，0 失败，另有 30 项默认跳过。单独运行了 5 项追踪接口测试和 2 项桌面会话回放，其中包括真实工程快照，只读核对最差路径、节点选择、错误请求、恢复、取消和修订隔离。Python 决策测试覆盖临界值舍入、缺失检查、复用证据、工况聚合冲突与计划绑定。

```text
cargo fmt --all --check
cargo build --locked --offline --workspace
cargo clippy --locked --offline --workspace --all-targets -- -D warnings
cargo test --locked --offline --workspace
python -B scripts/test_sf_hold_loop.py
```

从时序到版图的匹配覆盖已布线网络及扇出。三档方案调整同类金属负载，重新分配轨道可能改变相邻网络，需以每份实际填充版图的独立报告为准。工程估算、模块物理检查、规则覆盖和发布批准分别记录。私有工程、模型、适配器和对话实窗截图不随公开回归分发。

## v0.23.1 公开回归

以下示例使用合成单元或行为模型。独立工程的设计输入、工艺参数、工具日志和验证结果保留在各自的授权环境中。公开测试不能用于产品签核。

## 跨工具对话回归

运行 `cargo test -p sf-viewer --offline --locked focus_boundary_`。15 项离屏用例覆盖在 RTL 编辑器中按 Ctrl+J 并粘贴、版图快捷键隔离、失焦时禁止提交、中文候选取消和确认、命令面板打开时输入归属等场景。在 940 × 600 逻辑像素下同时打开多个侧栏，检查画布可用宽度至少为 300、切换标签后保留草稿、两种主题下均能点击“取消”而不执行第一步。使用 egui 事件回放，未覆盖系统输入法窗口的位置和原生按键时序。

`cargo test -p sf-agent --offline --locked dialog::` 验证行号、原始大小写、温度、否定条件及多步查看范围。`cargo test -p sf-viewer --offline --locked chat` 覆盖逐步确认、失败中止、工程与设计库隔离、预览撤销、晚到回复、输入法事件和超长粘贴。另检查路径跳转和工况切换时的对话与页面一致性，微小负裕量不能显示为零。

选择性用例 `replay_chat_inspection` 通过本机环境变量 `SF_STUDIO_CHAT_PROJECTS` 指定带摘要的工程目录清单，`SF_STUDIO_CHAT_DESIGN` 选择其中一个工程。依次核对 RTL 语法、同工况填充前后时序、验证摘要和已修复问题的版图标记，再收起、重新打开侧栏并输入首字符，核对网格、标记坐标和 GDS 摘要。该用例需要现有检查与修复记录，只回放历史证据，不会重新运行物理验证。

### 查询与组合指令的边界

`cargo test -p sf-agent --offline --locked dialog::sequence::language_edges` 验证中英文逗号与连接词之间的空格、重复分隔符和搜索对象名称。合成用例 `grid_queries_and_ambiguous_searches_are_read_only_even_with_model_selected` 在网格开与关两种状态下检查查询保持原状态，并确认有歧义的复合搜索不会提交给托管模型。

### 本机模型与原始问题

`cargo test -p sf-agent -p sf-viewer --offline --locked semantic_boundary_` 覆盖工具与画布问句、网格状态、带条件的搜索、未完成问题的页面绑定及模型回复。九种查看请求逐一交叉检查，九条对应组合应通过，另外 72 种组合应拒绝。条件、否定、引用、混合意图、工况参数和含工具缩写的网络名也有单独用例。这里使用模拟回包，无需连接推理服务。

`replay_chat_inspection` 在最后一次版图定位后，使用同一句口语化的保持时间请求，分别注入不相符的 Setup 和相符的 Hold 分类结果。先确认原画布与高亮仍在，再检查时序页返回的 Hold WNS、单位和关键路径来自绑定的本地记录。此项只检查回复分派和读数路径，不能衡量模型识别准确率。

### 工程切换与异步取消

`cargo test -p sf-viewer --offline --locked project_boundary_` 用合成工程和进程内通道测试往返切换、同路径重新打开、无路径画布替换、RTL 浮窗指向其他工程、模型回调和页面跳转同帧到达、断开连接后的延迟读取和版图加载。另检查读写期间的输入保留及 64 次询问后只保留最近 40 轮。这里检查的是界面丢弃失效回复的行为，后台推理或文件读取线程可能仍会自行完成。

### 同路径重开与快照绑定

`cargo test -p sf-viewer --offline --locked reload_boundary_` 在合成副本中替换同一路径的工程、RTL 和 GDS，验证打开、单击选中、双击重开和刷新时的差别。覆盖两个运行共享同一输入路径、工程摘要及设计库修订不一致、临时出现新修订、同长度 RTL 内容变化、带草稿切换、未发送文字保留、读取与保存回调失效和损坏的版图重开。既有的计划预览和历史任务测试另检查摘要失配时不能沿用旧记录。加载时核对不提供持续文件监控，外部修改完成后仍需刷新或重新打开。

### 跨工具取消与预览授权

`cargo test -p sf-viewer --offline --locked workflow_boundary_` 使用合成项目、消息通道和离屏 egui 帧检查以下行为。

- 载入对话框显示较长文件名时仍可点击“取消载入”。取消、新对话、切换页签、载入期间画布变更后，已排队的结果不得替换画布。读取失败后可独立发起新请求，手动打开的 GDS 不受无关对话的连接状态影响。
- 定位尚未绘制时，取消、超时、断开连接或离开页面都不会在后续帧移动视野。手动发起的同坐标定位仍能显示。单次确认不能跨过尚未显示的下一步。
- 任务编排与其他页签往返不能恢复旧的确认或复核勾选。在完整对话和右栏分别点击“新对话”，检查未提交的计划已撤销。替代计划因草稿被拒时也要撤销旧预览。以合成消息通道和回执检查已提交任务保持原状态。测试不会访问外部模型或提交验证。

### 输入法与侧栏

`cargo test -p sf-viewer --offline --locked composer_boundary_` 使用合成 egui 帧验证候选启用、取消、连续上屏、空候选退格、切换工程后迟到的提交和显式发送。侧栏测试覆盖 Ctrl+J 长按、附加修饰键、收起重开。940 × 600 下回填 12 行问题、输入跨行候选后，检查插入点是否位于输入框裁剪区域。1840 和 2560 逻辑像素宽度下检查正文列的水平跨度。合成键盘和输入法事件不覆盖系统候选窗或特定第三方输入法驱动。

### 时序和验证证据

`cargo test -p sf-viewer --offline --locked evidence_boundary_` 使用合成数据检查以下场景。

- 为 Setup 和 Hold 分别核实最差值及工况，允许不同工况并列最差。拒绝重复或缺失工况、错误的路径节点、无效端点计数以及与 WNS 符号矛盾的违规数。查询失败时保留原选项，指定温度成功后检查表头和选中工况。
- 构造无 STA 的 r5 检查记录和带填充副本的 r6 记录。分别改变父版本、工程标识、受检版图、参考网表、检查结果、原始报告、规则覆盖和填充记录，确认失效记录不能显示通过。测试文件只用于校验记录之间的引用关系。
- 对照六项逻辑明细重算联合验证中的通过声明，检查等价证明不完整、未知采样和反标覆盖不足。DRC、LVS、ERC 的通过标记要求受检版图已绑定、相应报错数明确为零。未执行规则及受检版图与布线版图的差异应单列提示。

### 版图定位与高亮

`cargo test -p sf-viewer --offline --locked probe_boundary_` 覆盖摘要、工艺单位、坐标顺序和范围、错误顶层、未结束的绘图、定位失败后的重试及连续目标替换。对话需要等到目标实际绘入画布并与原请求相符才返回成功。另用离屏 egui 帧检查以下显示行为。

- 零尺寸和非有限视口保留待定位状态。整型边界附近的跨零坐标保留半 DBU 中点，完成定位后手动平移不会触发再次居中。
- 检查芯片外侧 DRC 窗口、平移后目标离开视口的状态。深浅主题分别以 1、1.5、2 倍像素比检查双层描边和长标签截断。

选择性回放 `replay_chat_inspection` 使用已绑定快照，在右侧对话栏开启时绘制实际版图并确认高亮可见。只复查定位，不执行版图修改或外部检查。

## 工程对话回归

`sf-agent::dialog` 覆盖指令匹配、工况歧义、图层与行号边界。Studio 用合成输入检查对话导航、输入焦点、切换工程时清空上下文、迟到回复、授权边界、报告复核与视图操作。模拟界面覆盖 940 × 600、1024 × 640、1280 × 800、1710 × 960 和 1、1.25、1.5、2 倍像素比。独立窗口可用 `--studio-module agent` 或 `--studio-module timing --studio-chat` 打开。本机实测和可分发的合成样例分开保管。

需要配套 CLI 的 `chat_plan_is_a_bound_preview_without_output_or_approval` 验证预览不会创建输出或沿用授权。`studio_click_through_cli` 另验证点击确认后运行至 r2，保留旧任务和原始工程。

## 桌面交互回归

模块回归覆盖 RTL 短索引和长菜单、隐藏及筛选图层后的真实总数、不同主题下的画布尺寸、切换时序工况后的对象追踪、ns 与 ps 换算、缺失工况及检查项计数。负温度和裕量变化量不应被误标为失败。独立运行 `cargo test -p sf-viewer --locked --offline` 可复验。

实际窗口按 2560 × 1600 检查工作台、数字实现、分析验证、Agent 和版图工具。RTL、版图、时序、验证四页另检查深色及 1904 × 1247 窄窗口。测试时为实例单独设置 `--studio-store`，按 `--studio-module rtl`、`layout`、`timing`、`verify` 进入对应工具。工程截图与本地检查清单均不进入发行包。

主题测试覆盖浅色导航与工程表四列在 940 至 1920 逻辑点下的实际显示、深粉色细线的对比度、绿色数量徽标的文字对比度及一至四位数字的显示、中性控件颜色与图层颜色隔离、无偏好或偏好无效时默认浅色、手动切换并保存，以及单次启动参数不覆盖已保存的偏好。

按[界面规范](DESIGN.md)检查命令面板、工程选择顺序、对比度、RTL 诊断跳转和可收起的图层面板。`cargo test -p sf-viewer` 包含模拟 DPI 和窗口宽度的检查。真实截图与本地工程资料分开保管。

`studio_click_through_cli` 和 `route_from_home_to_new_layout` 是额外的集成测试。将编译出的查看器测试程序放在发行目录下的 `deps/`，将 `SF_STUDIO_TEST_PROJECT` 设为合成示例 `examples/rtl/pipe32/project.json` 的绝对路径，将 `SF_STUDIO_TEST_OUT` 设为新的绝对目录。用测试程序运行 `--ignored studio_click_through_cli route_from_home_to_new_layout`。核对本轮 GDS 摘要，旧报告不得沿用。此流程不执行物理签核。

## 构建与复核

在仓库根目录使用稳定版 Rust 和 Python 3.11 或更高版本运行。可选的 KLayout、Yosys、SAT 求解器及外部检查器需单独安装。

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
python -B -m unittest discover -s scripts -p "test_sf_*.py"
python -I -B scripts/rv32pipe/test_rv32pipe.py
python -I -B scripts/rv32pipe/verify.py
python -I -B scripts/minisoc/test_minisoc.py
python -B scripts/verify_agents.py --exe target/release/siliconforge
```

| 范围 | 可复现的检查 | 限制 |
|---|---|---|
| [Agent 中心](docs/agent-center.md) | 中英文计划、拒绝越权、单阶段授权、修复副本与双库复验、API 回环测试 | 离线回归使用原生主控，Codex 和托管模型通过额外的本机验收 |
| [联合验证](docs/verification.md) | 同激励四态仿真、两次证明、SDF 覆盖、端口互换定位、独立副本复验及 MCP | 受限单时钟模型，物理验证需另行运行 |
| [流水线 CPU](examples/rv32pipe/README.md) | 单步状态、指令编码、总线程序、异常和回放 | 二值同步模型，外接零等待存储器 |
| [MiniSoC](examples/minisoc/README.md) | GPIO、串口帧与故障注入 | Yosys 电路仿真，行为 SRAM |
| [时序回标](docs/backannotation.md) | 合成 RC 树、端子覆盖、单位、时序角、非法输入 | 内部回放不授予外部签核 |
| [静态电源](docs/power.md) | 理想电源、接触电阻、温度、过流和手算对照 | 无瞬态封装模型 |
| [提取监控](docs/extractor.md) | 模拟内存与磁盘不足、监控异常及退出状态 | 合成测试不执行商业规则 |
| [物理验证](docs/signoff.md) | 报告语法、布局与输入绑定、复验条件 | 需要自行配置授权工具和规则 |
| [逻辑验证](docs/logic.md) | RTL 诊断、VCD、错误期望值、门级比对、两次证明与单次 MCP 授权 | 组合或单时钟两态逻辑，布线数据库重建，未提取 GDS |

按[依赖说明](docs/logic.md)安装工具后运行 `python -B scripts/verify_logic.py` 与 `python -B scripts/verify_suite.py`。负例包含交换两个布线输出、删除过孔和错误期望值。一次本地流水线内部填充后估算达到了 100 MHz，独立提取及外部时序仍待验证。工程审查和发布决策保留给使用者。
