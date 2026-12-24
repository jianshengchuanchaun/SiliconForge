# RV32I 单周期核

[rv32i.v](rv32i.v) 提供 RV32I 基础整数指令集的 40 条操作，含 32 个整数寄存器、独立指令和数据端口、零等待执行、同步复位和同步异常。ISA 范围依据 [RISC-V Unprivileged ISA, RV32I](https://docs.riscv.org/reference/isa/v20260120/unpriv/rv32.html)。扩展指令、特权寄存器、中断、调试接口、总线等待和存储器本体均须另行实现。

## 时序与接口

- 上升沿采样，`rst` 高有效，清空 PC 和 x1 至 x31。x0 没有物理存储。每个无异常周期完成一条指令。
- 指令端口以字节地址 `pc` 取 32 位 `instr`。数据端口 `addr` 给出完整字节地址。外部读口在同一拍返回包含该字节的 32 位小端对齐字 `rdata`。读取及写入仅分别在 `mem_re` 或 `mem_we` 为 1 时有效。
- `wstrb[3:0]` 的 4 位对应 4 个 8 位小端字节通道。仅选中的 `wdata` 字节有效。所有请求按程序顺序完成，FENCE 在此接口上无需额外周期。
- `trap` 表示本拍遇到同步异常。异常拍冻结 PC，禁止通用寄存器写和存储请求。外部执行环境负责处理陷阱、替换指令或复位。仅在 `trap` 有效时读取 `cause`。分支未跳转时忽略目标对齐，JALR 在对齐检查前清除最低位。
- 异常码 0 为跳转目标未按字对齐，2 为非法指令，3 为断点，4 和 6 分别为读写地址未对齐。ECALL 使用单一执行环境的约定值 11。核中没有实现 M 模式特权状态。
- 状态展开顺序依次为 `ip`、`registers.word1` 至 `registers.word31`。每个 32 位字从最低位展开。前端会将寄存器层次改名为 `sfh1_wordN`。每一位对应 `sf_q(32*N+b)`，这里第 0 个字为 PC。

## 本地验证

在软件根目录下执行，使用公开合成单元，Python 仅依赖标准库。安装包自动选择同目录的 CLI，源码目录可使用 `--cli` 指定可执行文件。

```sh
python -I -B scripts/rv32i/test_rv32i.py
python -I -B scripts/rv32i/verify.py
```

检查 128 × 8 × 128 组 opcode、funct3 和 funct7 字段组合，附加 SYSTEM 字段扰动，寄存器字段在该组合网格中固定。门级程序执行检查使用独立 ROM 和逐字节 RAM，覆盖回环分支、跳转链接、访存和断点。另以固定种子回放 16,384 次状态转移，每次核对 107 个输出位及 1,024 个下一状态位。固定种子试验允许执行环境在异常后替换指令，不以此宣称形式证明或物理签核。

## English

This RV32I core implements the 40 base integer operations on a single-cycle, in-order, zero-wait interface. Instructions and data use byte addresses. The load port returns the aligned little-endian word. Apply only enabled store bytes. The execution environment handles synchronous traps, which suppress all side effects and hold the faulting PC. ECALL reports cause 11 by convention. Privileged architecture, extensions, interrupts and memory are outside this example. The commands above check independent ISA semantics, decode masks and program execution with a public synthetic cell map.
