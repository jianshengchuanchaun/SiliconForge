# RTL 与逻辑验证 / Logic verification

## 在 Studio 中运行

打开工作台里的数字工程。编辑与语法检查内置在 Rust 程序里。仿真和证明需要本机 Python 3.11 或更高版本、Yosys、Z3。大型证明可以加装 PySAT。使用与 Studio 同一环境的 Python，在 Windows 上确保命令为 `python`，Linux 上为 `python3`。可使用虚拟环境启动 Studio。CLI 以隔离模式执行，忽略用户站点和外部 PYTHONPATH。

```sh
python -m pip install yowasp-yosys z3-solver
python -m pip install python-sat
```

| 页面 | 操作 | 读结果 |
| --- | --- | --- |
| RTL 编辑 | 编辑后停顿约 350 ms 或点击 **检查语法** | 点击首条诊断跳转。行和列从 1 开始。可点击模块名导航 |
| RTL 编辑 | 选择顶层、周期数或 JSON 激励，点击 **RTL 仿真** | 使用当前草稿。点击波形选周期，悬停查看完整十六进制值 |
| 逻辑综合 | 打开已运行到综合的工程，点击 **综合后等价检查** | 比较封存 RTL 与 r1 的映射网表，可指定状态对应文件 |
| 逻辑综合 | 点击 **门级仿真** | 同一输入运行 RTL 和门级模型，报告第一次不一致的周期、信号、参考值和实际值 |
| 布线 | 点击 **布线后等价检查** | 从 r3 的实例、引脚、过孔、布线和端口重建网表，再与 RTL 比较 |

**串联检查** 依次执行当前可用的综合后证明、门级仿真和布线后证明。各项单独报告。修改工程后，请另存副本并重新运行流程，再做网表检查。编辑器支持 1 MiB 内的 Verilog 子集。语法通过后，综合仍需检查层次、位宽、驱动与映射。仿真使用单文件、自包含的可综合输入，拒绝外部文件指令与系统任务。

报告、草稿快照、VCD 和证明中间文件仅保存在本机。Windows 使用 `%LOCALAPPDATA%/SiliconForge/Studio/logic`，Linux 使用 `$XDG_DATA_HOME/SiliconForge/Studio/logic` 或 `~/.local/share/SiliconForge/Studio/logic`。通过 **复制报告路径** 打开所在目录。预览最多显示前 32 周期和 24 根信号。请将生成的网表和波形保留在授权环境内。

## Run the public example

Use the commands above to install Yosys and Z3. PySAT is optional. Launch Studio from the same environment. The bundled Rust editor works without Python. For a source checkout, build the debug CLI first. For an unpacked desktop archive, run the commands in the archive directory with its binaries on PATH.

```sh
python -B scripts/verify_logic.py
siliconforge db check-rtl examples/rtl/counter32.v
siliconforge db simulate-rtl examples/rtl/counter32.v rtl-demo --vectors examples/rtl/counter-vectors.json
```

The desktop archive includes a ready-to-run project. Each destination must be new.

```sh
siliconforge db build examples/rtl/counter32/project.json run-demo
siliconforge db equiv-synth run-demo/db proof-r1
siliconforge db simulate-gate run-demo/db gate-demo --vectors examples/rtl/counter-vectors.json
siliconforge db equiv-route run-demo/db proof-r3
```

Use `--cycles 32` for deterministic stimuli, or supply [JSON samples](../examples/rtl/counter-vectors.json). Each sample supplies every non-clock input. The simulator drives the clock. Decimal and hexadecimal values fit the port width. Optional `expect` entries can cover a subset of outputs. A clocked sample observes outputs after the rising edge. With combinational logic, each row supplies one settled input pattern.

Generate a longer trace from the five-stage processor reference model. The 512 samples include eight expected output buses per cycle. For an existing implementation of this same RTL, select this file under **激励** in the synthesis page.

```sh
python -B scripts/rv32pipe/pipe_model.py reference.json
siliconforge db simulate-rtl examples/rv32pipe/rv32pipe.v cpu-demo --vectors reference.json
```

## Evidence and scope / 结果与边界

- **SIMULATED** means the RTL ran without expected outputs. **PASS** and **FAIL** refer to the comparisons actually performed. View `wave.vcd` and `manifest.json`. Two-state simulation starts registers at zero. It models no SDF, timing checks, X/Z values or analog effects. 没有期望值时只记录仿真。有限激励通过仅覆盖这些向量。
- **EQUIVALENT** requires a proof for every output and next-state bit under the declared state correspondence and supported cell functions. **DIFFERENT** includes a counterexample. **INCONCLUSIVE** or an invocation error leaves the check unresolved. Optional `--map FILE` provides an explicit state correspondence. 支持组合逻辑及单上升沿时钟逻辑，证明不覆盖初值、异步时序或延时。
- Route checks validate supported r3 signal geometry and reconstruct its netlist. No independent GDS extraction, LVS, DRC or STA is implied. 布线后逻辑检查不授予物理签核或发布权限。
- The CLI returns JSON. Check `status` even when the process exits successfully. Input hashes and revision heads bind the results. The MCP host may grant one `run_analysis` call via `--allow-analysis equiv-synth|equiv-route|simulate-gate INPUT SHA256 NEW_DIR` on a selected database. Supply a state map for a proof or vectors for simulation. The agent receives summary metrics without local paths or waveforms. [MCP workflow](analyses.md)
