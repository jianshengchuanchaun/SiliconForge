# SiliconForge Studio v0.22.0 · 统一验证 / Verification

**中文**　打开数字工程，进入 **验证管理器 → 验证总览 → Agent 串联验证**。先完成布线、GDS 导出和 STA，至少需要 r5。修改过 RTL 时请另存工程副本并重新实现。总览分开显示逻辑、时序和物理检查。点击 **报告路径**、**tb.v** 或 **wave.vcd** 复制对应路径。

**English**　Open a digital project in **验证管理器 → 验证总览** and choose **Agent 串联验证**. The suite requires a timed database through r5. Save edited RTL as a separate project and rebuild it first. The dashboard separates logic, timing and physical evidence. Use the report, testbench and waveform buttons to copy local paths.

| Studio | CLI · `siliconforge db` | 操作 / Evidence |
| --- | --- | --- |
| RTL 编辑 → 生成 Testbench | `testbench` | 当前草稿生成 `tb.v` 与 `vectors.json` / Generate a bench and replayable vectors |
| RTL 编辑 → 四态 RTL 仿真 | `four-rtl` | 查看 X、Z 和首次差异 / Inspect unknowns, high impedance and first mismatch |
| 逻辑综合 → 综合后等价检查 | `equiv-synth` | RTL 与 r1 综合网表 / Prove outputs and next state against r1 |
| 逻辑综合 → 四态门级 | `four-gate` | 同激励逐周期比较 / Compare r1 gates with RTL and supplied expectations |
| 布线 → 布线后等价检查 | `equiv-route` | 从 r3 实例和布线重建网表 / Prove the reconstructed r3 netlist |
| 布线 → SDF 反标仿真 | `simulate-sdf` | 查看延时、波形和时序违规 / Inspect delays, waveform and timing violations |

## 快速复现 / Reproduce the synthetic checks

按[安装说明](logic.md)配置 Python 3.11+、Yosys 和 Z3。源码版先运行 `cargo build --locked -p sf-cli`。以下脚本自动创建临时工程，覆盖六项检查、错误期望、单次 MCP 授权和 ALU 修复。只使用合成样例。

Follow the [setup guide](logic.md) for Python 3.11+, Yosys and Z3. For a source checkout, build the debug CLI first. The script creates temporary projects and exercises all six checks, a wrong expectation, one-shot MCP access and ALU repair. Use `--exe` to select a specific CLI.

```sh
python -B scripts/verify_suite.py
```

以下命令在解压后的桌面发行包根目录运行，确保其程序目录位于 PATH。每次使用新的输出目录。第二条命令的六周期计数器示例应得到逻辑与 STA 通过、物理检查未验证、总状态待定。

Run these commands from the extracted desktop package with its executables on PATH. Use fresh output directories. The six-cycle counter should report `logic_status=PASS`, `timing_status=PASS`, `physical_status=NOT_VERIFIED` and overall `INCONCLUSIVE`.

```sh
siliconforge db build examples/rtl/counter32/project.json demo
siliconforge db verify-suite demo/db demo/verification-suite --vectors examples/rtl/counter-vectors.json
siliconforge db simulate-sdf demo/db replay --sdf demo/verification-suite/simulate-sdf/design.sdf --vectors demo/verification-suite/testbench/vectors.json
```

读取 `demo/verification-suite/manifest.json`。各阶段报告绑定输入摘要和数据库版本。重新打开工程时，管理器可读取与 `db` 同级的 `verification-suite` 目录及下例的诊断目录。请将工程、网表、激励、波形和报告保留在授权环境中。

Read the summary and each stage's `manifest.json`. Stage hashes bind the evidence to the inputs and revisions. Studio recognizes matching history in `verification-suite` and the diagnostic folders beside `db`. Keep designs, netlists, vectors, waveforms and reports in the authorized environment.

## 四态仿真与激励 / Four-state simulation and stimuli

```sh
siliconforge db testbench examples/rv32pipe/rv32pipe.v bench --top rv32pipe --cycles 512
siliconforge db four-rtl examples/rv32pipe/rv32pipe.v rtl-run --vectors bench/vectors.json
siliconforge db four-gate demo/db gate-run --vectors examples/rtl/counter-vectors.json
```

- `--cycles` 取 1 至 4096，默认 32，与 `--vectors` 二选一。`--top` 适用于独立 RTL。原版五级核示例最多可生成 512 周期的独立参考值。通用设计按端口生成激励，参考值由使用者提供。[JSON 样例](../examples/rtl/counter-vectors.json)每行指定全部非时钟输入，可选 `expect` 指定部分或全部输出。
- Choose `--cycles` (1–4096, default 32) or `--vectors`. Standalone RTL accepts `--top`. The unmodified pipeline example has a reference model for up to 512 cycles. For general designs the generator drives inputs, including recognized resets. Supply expected outputs in the [vector format](../examples/rtl/counter-vectors.json). Each row sets every non-clock input.
- 单驱动组合逻辑或单上升沿时钟，寄存器初值 X，零延时。独立四态检查支持 `"x"`、`"z"`、`"0b10xz"`。SDF 和串联流程使用已知 0/1 激励。
- The four-state model covers single-driver combinational logic or a single rising-edge clock. Registers start at X. Outputs settle at zero delay. Use X/Z vectors in standalone four-state runs and known binary values for timed or full-suite runs.

## 延时与等价 / Timing and equivalence

- `verify-suite` 可选 `--map FILE` 指定两次证明的状态对应。等价证明比较二态输出与次态。r3 检查使用数据库连接，最终 GDS 器件与连通性仍需独立提取及 LVS。
- `--map FILE` selects a state correspondence for both proofs. The proofs compare two-state outputs and next state. Final GDS connectivity requires independent extraction and LVS.
- `simulate-sdf` 和 `verify-suite` 支持 `--corner NAME` 和 `--sdf FILE`。默认选库中首个工况，根据填充前布线生成估算延时。导入文件须匹配设计、工况和版本。回放本工具生成的 SDF 只能验证反标流程。
- Both commands default to the first library corner and estimated pre-fill delays. Imported SDF must match the selected design, revision and corner. The supported flat SDF 3.0 subset uses 1 ps units, 1 fs resolution, absolute `IOPATH`, `INTERCONNECT` and `SETUPHOLD`. Triples use the typical value. Replaying generated SDF checks the annotation path.
- 延时仿真使用二态惯性事件模型，寄存器初值为零，记录违规且不注入 X。标注覆盖率只统计支持的模型。
- Timed simulation is two-state with inertial delays and zero-initialized registers. Timing violations are reported without X injection. Coverage measures annotations for the supported model only.

## 故障定位与副本修复 / Localization and repair

在 **验证管理器** 选择 **注入输出互换 → 副本诊断与修复**。也可选择 **对照可信设计库**，提供同源已知正确的参考库。点击发现项中的 **RTL 第 N 行** 或 **定位版图** 查看相应位置。先检查定位置信度，失配输出可能只是观测点。

Choose a fault or a trusted reference in the verification manager, then **副本诊断与修复**. Follow the RTL and layout links when coordinates are available. Inspect the confidence and reason. A failing output can be an observation point downstream of the cause.

```sh
siliconforge db build examples/rtl/alu8/project.json alu
siliconforge db repair-logic alu/db alu/diagnostic-swap-outputs --fault swap-outputs
siliconforge db localize alu/diagnostic-swap-outputs/diagnosis/faulty trace --proof alu/diagnostic-swap-outputs/diagnosis/before
```

- 在副本上支持单处门型错误 `wrong-gate`、输出互换 `swap-outputs`、缺少一个过孔 `missing-via`。处理现有差异时使用 `repair-logic CANDIDATE NEW_DIR --reference CLEAN_DB`，要求前序版本一致。无法唯一修复或仍有额外差异时停止。
- Choose exactly one of `--fault` and `--reference`. The bounded edit must restore the trusted checkpoint exactly. The ALU example should identify `y0` and `y1`, reprove the design and reproduce the reference GDS in a separate directory. `localize` takes the matching proof directory, repeats the proof and checks any SAT witness.
- `GENERATED` 只表示已生成，`SIMULATED` 只表示无参考运行。检查 `unknown_samples`、`first_mismatch`、`timing_violations` 和 `status`。即使程序正常退出，`FAIL`、`DIFFERENT`、`INCONCLUSIVE` 也需要处理。
- `GENERATED` means files were written. `SIMULATED` records an unchecked run. Unresolved X/Z samples block a clean four-state result. Review `status` even on exit code zero. `REVERIFIED` confirms bounded repair, reproof, matching GDS and applicable STA. Fresh physical checks and human approval remain separate. `release_allowed` stays false.

## Agent 与 MCP / Agent access

宿主指定设计库、输入文件、文件的 SHA-256 和新目录。将下方 `VECTOR_SHA256` 换成打印的 64 位十六进制值。Agent 读取 `design_status` 的 `head`，作为 `expected_head` 调用一次 `run_analysis`。

The host selects a database, vector file, its SHA-256 and a new destination. Replace `VECTOR_SHA256` with the printed digest. Read `head` from `design_status` and pass it as `expected_head` to one `run_analysis` call. Changed inputs, stale heads and reused grants are rejected.

```sh
python -c "import hashlib,pathlib; print(hashlib.sha256(pathlib.Path('examples/rtl/counter-vectors.json').read_bytes()).hexdigest())"
siliconforge mcp --design-db demo/db --allow-analysis verify-suite examples/rtl/counter-vectors.json VECTOR_SHA256 mcp-demo
```

单项授权也支持 `four-gate` 或 `simulate-sdf`。修复与故障注入通过明确的 UI 或 CLI 操作执行。

The host can also grant `four-gate` or `simulate-sdf` individually. Repair and fault injection require explicit UI or CLI selection.


### Review / 人工复核

When individual checks pass but the process stack or rule coverage needs confirmation, or the checked GDS differs from the routed STA layout, the suite returns `REVIEW_REQUIRED`. Check `review_reasons` and any separate post-fill estimate. A repaired design without STA stays `REPAIRED`.

单项通过时，若工艺栈或规则覆盖仍待确认，或物理检查与填充前时序使用了不同的版图，汇总会显示 `REVIEW_REQUIRED`。可查看 `review_reasons` 和单独的填充后时序估算。未运行 STA 的修复副本保留 `REPAIRED` 状态。
