# SiliconForge Studio v0.21.0 公开回归

以下示例使用合成单元或行为模型。独立工程的设计输入、工艺参数、工具日志和验证结果保留在各自的授权环境中。公开测试不能用于产品签核。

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
```

| 范围 | 可复现的检查 | 限制 |
|---|---|---|
| [流水线 CPU](examples/rv32pipe/README.md) | 单步状态、指令编码、总线程序、异常和回放 | 二值同步模型，外接零等待存储器 |
| [MiniSoC](examples/minisoc/README.md) | GPIO、串口帧与故障注入 | Yosys 电路仿真，行为 SRAM |
| [时序回标](docs/backannotation.md) | 合成 RC 树、端子覆盖、单位、时序角、非法输入 | 内部回放不授予外部签核 |
| [静态电源](docs/power.md) | 理想电源、接触电阻、温度、过流和手算对照 | 无瞬态封装模型 |
| [提取监控](docs/extractor.md) | 模拟内存与磁盘不足、监控异常及退出状态 | 合成测试不执行商业规则 |
| [物理验证](docs/signoff.md) | 报告语法、布局与输入绑定、复验条件 | 需要自行配置授权工具和规则 |
| [逻辑验证](docs/logic.md) | RTL 诊断、VCD、错误期望值、门级比对、两次证明与单次 MCP 授权 | 组合或单时钟两态逻辑，布线数据库重建，未提取 GDS |

按[依赖说明](docs/logic.md)安装工具后运行 `python -B scripts/verify_logic.py`。负例包含交换两个布线输出、删除过孔和错误期望值。一次本地流水线内部填充后估算达到了 100 MHz，独立提取及外部时序仍待验证。工程审查和发布决策保留给使用者。
