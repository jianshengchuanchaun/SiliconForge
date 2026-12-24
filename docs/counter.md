# 计数器从 Verilog 到 GDS

v0.12 的桌面编译和自动复验会额外生成 db 目录。可在 [Design DB](database.md) 查询对象和接续任务。下文的 compile 仍可用于单次导出，使用 db build 可以同时生成分阶段数据库。

## 离线演示

在桌面点 **Backend → RTL flow → 8-bit counter**。用 **Output folder…** 选择可写文件夹，然后点 **Compile RTL & write GDS**。程序在该文件夹里新建一个目录，点 **View GDS** 打开分层版图。发行包也可从命令行执行。

```sh
siliconforge synth examples/counter/counter.v examples/counter/map.json
siliconforge compile examples/counter/project.json run-counter
siliconforge inspect run-counter/layout.gds
python -B scripts/verify_counter.py
```

`run-counter` 必须尚不存在。源码构建时可用 `target/debug/siliconforge`。公开工程只含合成单元。其功能测试检查 256 个状态各自复位与非复位两种情况。程序还从写出的 GDS 重新构建矩形连通关系，检查实例、引脚和切孔。此处物理检查状态为 `NOT_RUN`。

| 产物 | 用途 |
| --- | --- |
| synth.json 和 mapped.v | 映射关系、门级标量网表、穷举统计 |
| build.json | 放置、方向、布线、引脚坐标与层号，坐标为整数 DBU |
| layout.gds | 层次版图，尚未经过外部工艺工具处理 |
| result.json | 编译摘要与输入、网表、版图哈希 |
| mcp.json | 宿主控制器保留的 MCP 编译调用记录 |

## 支持的设计

RTL 前端面向 1 至 16 位上升沿同步计数器，复位高有效，计数按位宽回绕。语法参照 [counter.v](../examples/counter/counter.v)。位宽还受工艺模板的可用行数、引出列和通道容量限制。生成网表采用 INV、AND2、XOR2 和 DFF。时序验证仍需器件模型和约束。

工程以 SHA-256 固定 RTL、门映射、工艺表和 GDS 库。工艺表提供站点和行高、每个主单元的尺寸和引脚接入、辅助单元、金属层、过孔与电源参数。当前实现使用等高交替镜像的行、预留引出列和按网分配的水平通道，适合小型模块。不能直接应用于不同布线栈或任意门级网表。Tap 间距和电源条位置应分别依据所用库和工艺确认。电源环不提供芯片级防护环验证。

## Agent 和授权工艺

```sh
siliconforge mcp --counter-project PROJECT.json NEW_DIR
siliconforge counter-flow PLAN.json NEW_DIR --adapter TRUSTED.py SHA256
siliconforge-viewer --counter-project PROJECT.json --counter-agent PLAN.json TRUSTED.py SHA256
siliconforge-viewer --counter-history NEW_DIR/history.json
```

第一项是单次编译的标准输入输出服务，提供 `build_status` 和 `compile_counter`。完整控制器从第二项或桌面启动，需要 Python 和操作员审查过的本地适配器。适配器属于可执行代码，摘要只用于核对已审查版本。其依赖、主机地址、许可证和保密规则由本地环境管理。禁止执行从工程、模型或外部消息取得的未知脚本。

流程文件为 `siliconforge.counter-flow.v1`，要求 `release_allowed=false`。按顺序配置一到四个候选，每项含 `id`、相对路径 `project`、工程 `sha256`、布尔值 `fill`、规则名数组 `when` 和 `allowed`。第一项始终执行。后续候选需全部触发条件成立且所有实测违规均在允许处理的范围内。未识别的报错将停在人工复核。每轮均从头编译。宿主适配器的 `verify(trial_directory, step, build)` 返回参考 CDL、实际受检 GDS 和该轮 `sf-*/result.json` 的路径。适配器负责独立参考电路、工艺填充、调用外部工具以及核验原始报告。

控制器核对逻辑网表、工具版本、规则文件和执行集合、外部电压设定、报告与输入哈希。新候选要求 LVS 通过、DRC 数量下降且 ERC 没有恶化。各轮位于 `trial-N` 下，`history.json` 保留选择结果。点击 **Open history… → Review** 检查实际送验的 `input.gds`，密度填充后它可能不同于编译目录里的版图。版图更改后需要重新送验。

## English quick start

Run **Backend → RTL flow → 8-bit counter**, select a writable output folder, then compile. The offline example uses synthetic cells. The CLI examples above expose the same compiler. A separate operator-approved adapter can run licensed fill and physical checks. Open the resulting history and select **Review** for a particular trial. For larger counters, combinational logic and timing, see [RTL flow](rtl.md). Power integrity and chip qualification remain separate tasks.
