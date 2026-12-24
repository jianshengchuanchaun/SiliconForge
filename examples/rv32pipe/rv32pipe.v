// RV32I in-order IF / ID / EX / MEM / WB. Separate zero-wait memory ports.
// Byte-addressed, little endian. Loads sample the aligned word at MEM.
// A trap is reported after older instructions drain, with pc at the fault.
// Let the environment replace instr at that address for the next fetch.
module rv32pipe (
    input wire clk, rst,
    input wire [31:0] instr, rdata,
    output wire [31:0] pc, addr, wdata,
    output wire mem_we, mem_re,
    output wire [3:0] wstrb,
    output wire trap,
    output wire [3:0] cause
);
    reg [31:0] ip;
    reg [31:0] id_pc, id_ir;
    reg id_valid;
    reg [31:0] ex_pc, ex_ir, ex_a, ex_b;
    reg ex_valid;
    reg [31:0] m_result, m_rhs;
    reg [4:0] m_rd;
    reg [2:0] m_fn;
    reg m_load, m_store, m_write, m_fault;
    reg [3:0] m_cause;
    reg [31:0] w_value;
    reg [4:0] w_rd;
    reg w_write, w_fault;
    reg [3:0] w_cause;
    reg from_ma, from_mb, from_wa, from_wb;

    wire [4:0] id_rs1, id_rs2, rd, shift_count;
    wire [6:0] id_op, opcode, upper;
    wire [31:0] rf_a, rf_b, decode_a, decode_b, lhs, rhs;
    wire id_use1, id_use2, stall, flush, draining, redirect;
    wire [31:0] sequential, plus4, target, jump_pc, data_addr;
    wire [31:0] imm_i, imm_s, imm_b, imm_j, imm_u, opb, arith;
    wire [31:0] result, bitwise, shifted, upper_result, execute_value;
    wire [19:0] sign;
    wire [2:0] fn;
    wire shift_right, shift_signed;
    wire op, opi, ordinary, alternate, legal_alu, branch, taken;
    wire lui, auipc, jal, jalr, load, store, fence, ecall, ebreak;
    wire eq, less, less_u, diff_sign, do_sub, bad_word, bad_half;
    wire bad_load, bad_store, bad_target, illegal, fault, transfer;
    wire [3:0] fault_code;
    wire [15:0] half_in;
    wire [7:0] byte_in;
    wire [3:0] byte_mask, half_mask;
    wire [31:0] load_data;

    // IF. Keep the fetch address unchanged for load-use stalls. On an
    // exception, discard ID and IF and wait until the trap reaches WB.
    assign pc = ip;
    assign sequential = ip + 32'd4;
    assign draining = m_fault | w_fault;
    assign redirect = ex_valid & transfer;
    assign flush = redirect | fault | draining;

    // ID. A same-edge write is visible to the instruction entering EX.
    // Only genuine register dependencies stall. An immediate may happen
    // to contain the same bit pattern as the pending load destination.
    assign id_rs1 = id_ir[19:15];
    assign id_rs2 = id_ir[24:20];
    assign id_op = id_ir[6:0];
    assign id_use2 = (id_op == 7'h33) | (id_op == 7'h63) | (id_op == 7'h23);
    assign id_use1 = id_use2 | (id_op == 7'h03) | (id_op == 7'h13) | (id_op == 7'h67);
    assign stall = ex_valid & load & id_valid & ~(rd == 5'd0) &
                   ((id_use1 & (rd == id_rs1)) | (id_use2 & (rd == id_rs2)));

    pipe_bank registers(
        .clk(clk), .rst(rst), .we(w_write), .waddr(w_rd),
        .raddr_a(id_rs1), .raddr_b(id_rs2), .wdata(w_value), .rdata_a(rf_a), .rdata_b(rf_b)
    );
    assign decode_a = (w_write & (w_rd == id_rs1)) ? w_value : rf_a;
    assign decode_b = (w_write & (w_rd == id_rs2)) ? w_value : rf_b;

    // EX. EX/MEM takes precedence over MEM/WB when both write the same
    // register. Loads are forwarded from MEM/WB after the interlock.
    wire forwardable;
    assign forwardable = ex_valid & ~(rd == 5'd0) &
                       ((legal_alu ^ lui ^ auipc) ^ ((jal ^ jalr) & (target[1:0] == 2'd0)));
    assign lhs = (from_ma ? m_result : 32'd0) ^ (from_wa & ~from_ma ? w_value : 32'd0) ^
                 (~from_ma & ~from_wa ? ex_a : 32'd0);
    assign rhs = (from_mb ? m_result : 32'd0) ^ (from_wb & ~from_mb ? w_value : 32'd0) ^
                 (~from_mb & ~from_wb ? ex_b : 32'd0);
    assign opcode = ex_ir[6:0];
    assign upper = ex_ir[31:25];
    assign fn = ex_ir[14:12];
    assign rd = ex_ir[11:7];
    assign sign = ex_ir[31] ? 20'hfffff : 20'd0;
    assign imm_i = {sign, ex_ir[31:20]};
    assign imm_s = {sign, ex_ir[31:25], ex_ir[11:7]};
    assign imm_b = {sign, ex_ir[7], ex_ir[30:25], ex_ir[11:8], 1'b0};
    assign imm_j = {sign[11:0], ex_ir[19:12], ex_ir[20], ex_ir[30:21], 1'b0};
    assign imm_u = {ex_ir[31:12], 12'd0};

    assign op = opcode == 7'h33;
    assign opi = opcode == 7'h13;
    assign ordinary = upper == 7'd0;
    assign alternate = upper == 7'h20;
    assign legal_alu = (op & (ordinary | (alternate & ((fn == 3'd0) | (fn == 3'd5))))) |
                       (opi & (~(fn[1:0] == 2'd1) | ordinary | (alternate & (fn == 3'd5))));
    assign lui = opcode == 7'h37;
    assign auipc = opcode == 7'h17;
    assign jal = opcode == 7'h6f;
    assign jalr = (opcode == 7'h67) & (fn == 3'd0);
    assign branch = (opcode == 7'h63) & ~(fn[2:1] == 2'd1);
    assign load = (opcode == 7'h03) & ((fn[1] == 1'b0) | (fn == 3'd2));
    assign store = (opcode == 7'h23) & ~fn[2] & ~(fn[1:0] == 2'd3);
    assign fence = (opcode == 7'h0f) & (fn == 3'd0);
    assign ecall = ((((ex_ir[3:0] == 4'd3) & (ex_ir[7:4] == 4'd7)) & ((ex_ir[11:8] == 4'd0) & (ex_ir[15:12] == 4'd0))) & (((ex_ir[19:16] == 4'd0) & (ex_ir[23:20] == 4'd0)) & ((ex_ir[27:24] == 4'd0) & (ex_ir[31:28] == 4'd0))));
    assign ebreak = ((((ex_ir[3:0] == 4'd3) & (ex_ir[7:4] == 4'd7)) & ((ex_ir[11:8] == 4'd0) & (ex_ir[15:12] == 4'd0))) & (((ex_ir[19:16] == 4'd0) & (ex_ir[23:20] == 4'd1)) & ((ex_ir[27:24] == 4'd0) & (ex_ir[31:28] == 4'd0))));
    assign illegal = ~(((legal_alu ^ lui) ^ (auipc ^ jal)) ^ ((jalr ^ branch) ^ (load ^ store)) ^ ((fence ^ ecall) ^ ebreak));
    // Difference-sign operands determine the comparison without overflow.
    assign opb = opi ? imm_i : rhs;
    assign do_sub = (fn[2:1] == 2'd1) | (op & alternate);
    assign arith = do_sub ? (lhs - opb) : (lhs + opb);
    assign diff_sign = lhs[31] ^ opb[31];
    assign less = diff_sign ? lhs[31] : arith[31];
    assign less_u = diff_sign ? opb[31] : arith[31];
    wire [31:0] equal0, borrow0;
    assign equal0 = ~(lhs ^ rhs);
    assign borrow0 = ~lhs & rhs;
    wire [15:0] equal1, borrow1;
    assign equal1 = {equal0[31], equal0[29], equal0[27], equal0[25], equal0[23], equal0[21], equal0[19], equal0[17], equal0[15], equal0[13], equal0[11], equal0[9], equal0[7], equal0[5], equal0[3], equal0[1]} & {equal0[30], equal0[28], equal0[26], equal0[24], equal0[22], equal0[20], equal0[18], equal0[16], equal0[14], equal0[12], equal0[10], equal0[8], equal0[6], equal0[4], equal0[2], equal0[0]};
    assign borrow1 = {borrow0[31], borrow0[29], borrow0[27], borrow0[25], borrow0[23], borrow0[21], borrow0[19], borrow0[17], borrow0[15], borrow0[13], borrow0[11], borrow0[9], borrow0[7], borrow0[5], borrow0[3], borrow0[1]} ^ ({equal0[31], equal0[29], equal0[27], equal0[25], equal0[23], equal0[21], equal0[19], equal0[17], equal0[15], equal0[13], equal0[11], equal0[9], equal0[7], equal0[5], equal0[3], equal0[1]} & {borrow0[30], borrow0[28], borrow0[26], borrow0[24], borrow0[22], borrow0[20], borrow0[18], borrow0[16], borrow0[14], borrow0[12], borrow0[10], borrow0[8], borrow0[6], borrow0[4], borrow0[2], borrow0[0]});
    wire [7:0] equal2, borrow2;
    assign equal2 = {equal1[15], equal1[13], equal1[11], equal1[9], equal1[7], equal1[5], equal1[3], equal1[1]} & {equal1[14], equal1[12], equal1[10], equal1[8], equal1[6], equal1[4], equal1[2], equal1[0]};
    assign borrow2 = {borrow1[15], borrow1[13], borrow1[11], borrow1[9], borrow1[7], borrow1[5], borrow1[3], borrow1[1]} ^ ({equal1[15], equal1[13], equal1[11], equal1[9], equal1[7], equal1[5], equal1[3], equal1[1]} & {borrow1[14], borrow1[12], borrow1[10], borrow1[8], borrow1[6], borrow1[4], borrow1[2], borrow1[0]});
    wire [3:0] equal3, borrow3;
    assign equal3 = {equal2[7], equal2[5], equal2[3], equal2[1]} & {equal2[6], equal2[4], equal2[2], equal2[0]};
    assign borrow3 = {borrow2[7], borrow2[5], borrow2[3], borrow2[1]} ^ ({equal2[7], equal2[5], equal2[3], equal2[1]} & {borrow2[6], borrow2[4], borrow2[2], borrow2[0]});
    wire [1:0] equal4, borrow4;
    assign equal4 = {equal3[3], equal3[1]} & {equal3[2], equal3[0]};
    assign borrow4 = {borrow3[3], borrow3[1]} ^ ({equal3[3], equal3[1]} & {borrow3[2], borrow3[0]});
    wire equal5, borrow5;
    assign equal5 = equal4[1] & equal4[0];
    assign borrow5 = borrow4[1] ^ (equal4[1] & borrow4[0]);
    wire left_lt;
    assign left_lt = borrow5 ^ ((lhs[31] ^ rhs[31]) & ~fn[1]);
    assign eq = equal5;
    assign taken = (fn[2] & left_lt) ^ (~fn[2] & eq) ^ fn[0];
    assign bitwise = fn[1] ? (fn[0] ? (lhs & opb) : (lhs | opb)) : (lhs ^ opb);
    assign shift_count = opb[4:0];
    assign shift_right = fn[2];
    assign shift_signed = ex_ir[30];
    pipe_shift shifter(.a(lhs), .count(shift_count), .right(shift_right), .arith(shift_signed), .y(shifted));
    // Decode one-hot ALU contributions in parallel. These opcodes cannot overlap.
    wire [31:0] shift_part, arith_part, logic_part, const_part, addr_part, link_part;
    wire cmp_bit;
    assign shift_part = (legal_alu & (fn[1:0] == 2'd1)) ? shifted : 32'd0;
    assign arith_part = (legal_alu & (fn == 3'd0)) ? arith : 32'd0;
    assign logic_part = (legal_alu & fn[2] & ~(fn[1:0] == 2'd1)) ? bitwise : 32'd0;
    assign cmp_bit = ((legal_alu & (fn == 3'd2)) & less) ^ ((legal_alu & (fn == 3'd3)) & less_u);
    assign result = (arith_part ^ {31'd0, cmp_bit}) ^ (logic_part ^ shift_part);
    assign upper_result = auipc ? (ex_pc + imm_u) : imm_u;
    assign const_part = (lui ^ auipc) ? upper_result : 32'd0;
    assign addr_part = (load ^ store) ? data_addr : 32'd0;
    assign link_part = (jal ^ jalr) ? plus4 : 32'd0;
    assign execute_value = result ^ ((const_part ^ addr_part) ^ link_part);
    assign data_addr = lhs + (store ? imm_s : imm_i);
    assign bad_word = (fn == 3'd2) & ~(data_addr[1:0] == 2'd0);
    assign bad_half = fn[0] & data_addr[0];
    assign bad_load = load & (bad_half | bad_word);
    assign bad_store = store & (bad_half | bad_word);

    // Transfers resolve in EX. JALR clears bit zero before the IALIGN test.
    assign plus4 = ex_pc + 32'd4;
    assign jump_pc = ex_pc + (jal ? imm_j : imm_b);
    assign target = jalr ? {data_addr[31:1], 1'b0} : jump_pc;
    assign transfer = (jal ^ jalr) ^ (branch & taken);
    assign bad_target = transfer & ~(target[1:0] == 2'd0);
    assign fault = ex_valid & (((illegal ^ ecall) ^ ebreak) ^ ((bad_load ^ bad_store) ^ bad_target));
    assign fault_code = illegal ? 4'd2 : ecall ? 4'd11 : ebreak ? 4'd3 :
                        bad_load ? 4'd4 : bad_store ? 4'd6 : 4'd0;

    // MEM. Side effects are valid only for non-faulting operations.
    assign addr = m_result;
    assign mem_we = m_store & ~rst;
    assign mem_re = m_load & ~rst;
    assign byte_mask = m_result[1] ? (m_result[0] ? 4'h8 : 4'h4) : (m_result[0] ? 4'h2 : 4'h1);
    assign half_mask = m_result[1] ? 4'hc : 4'h3;
    assign wstrb = mem_we ? (m_fn[1] ? 4'hf : m_fn[0] ? half_mask : byte_mask) : 4'h0;
    assign wdata = m_fn[1] ? m_rhs : m_fn[0] ? {m_rhs[15:0], m_rhs[15:0]} :
                   {m_rhs[7:0], m_rhs[7:0], m_rhs[7:0], m_rhs[7:0]};
    assign half_in = m_result[1] ? rdata[31:16] : rdata[15:0];
    assign byte_in = m_result[0] ? half_in[15:8] : half_in[7:0];
    assign load_data = m_fn[1] ? rdata :
                       m_fn[0] ? {((~m_fn[2] & half_in[15]) ? 16'hffff : 16'd0), half_in} :
                               {((~m_fn[2] & byte_in[7]) ? 24'hffffff : 24'd0), byte_in};
    // WB. The synchronous reset has priority over a pending write.
    assign trap = w_fault & ~rst;
    assign cause = trap ? w_cause : 4'd0;

    always @(posedge clk) begin
        if (rst) begin
            ip <= 32'd0;
            id_pc <= 32'd0;
            id_ir <= 32'd0;
            id_valid <= 1'd0;
            ex_pc <= 32'd0;
            ex_ir <= 32'd0;
            ex_a <= 32'd0;
            ex_b <= 32'd0;
            ex_valid <= 1'd0;
            m_result <= 32'd0;
            m_rhs <= 32'd0;
            m_rd <= 5'd0;
            m_fn <= 3'd0;
            m_load <= 1'd0;
            m_store <= 1'd0;
            m_write <= 1'd0;
            m_fault <= 1'd0;
            m_cause <= 4'd0;
            w_value <= 32'd0;
            w_rd <= 5'd0;
            w_write <= 1'd0;
            w_fault <= 1'd0;
            w_cause <= 4'd0;
            from_ma <= 1'd0;
            from_mb <= 1'd0;
            from_wa <= 1'd0;
            from_wb <= 1'd0;
        end else begin
            ip <= redirect ? ((target[1:0] == 2'd0) ? target : ex_pc) : (fault ? ex_pc : (draining | stall) ? ip : sequential);
            id_pc <= stall ? id_pc : ip;
            id_ir <= stall ? id_ir : instr;
            id_valid <= ~flush;
            ex_pc <= id_pc;
            ex_ir <= id_ir;
            ex_a <= decode_a;
            ex_b <= decode_b;
            ex_valid <= id_valid & ~stall & ~flush;
            m_result <= execute_value;
            m_rhs <= rhs;
            m_rd <= rd;
            m_fn <= fn;
            m_load <= ex_valid & load & ~bad_load;
            m_store <= ex_valid & store & ~bad_store;
            m_write <= ex_valid & ~(rd == 5'd0) & (legal_alu | lui | auipc |
                       (load & ~bad_load) | ((jal | jalr) & ~bad_target));
            m_fault <= fault;
            m_cause <= fault_code;
            w_value <= m_load ? load_data : m_result;
            w_rd <= m_rd;
            w_write <= m_write;
            w_fault <= m_fault;
            w_cause <= m_cause;
            from_ma <= forwardable & (rd == id_rs1);
            from_mb <= forwardable & (rd == id_rs2);
            from_wa <= m_write & (m_rd == id_rs1);
            from_wb <= m_write & (m_rd == id_rs2);
        end
    end
endmodule


// A single right barrel shifter implements left shifts by reversing bit order.
module pipe_shift (
    input wire [31:0] a, input wire [4:0] count,
    input wire right, arith, output wire [31:0] y
);
    wire [31:0] x, s1, s2, s4, s8, s16;
    wire [15:0] fill;
    assign x = right ? a : {a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7], a[8], a[9], a[10], a[11], a[12], a[13], a[14], a[15], a[16], a[17], a[18], a[19], a[20], a[21], a[22], a[23], a[24], a[25], a[26], a[27], a[28], a[29], a[30], a[31]};
    assign fill = (right & arith & a[31]) ? 16'hffff : 16'd0;
    assign s1 = count[0] ? {fill[0], x[31:1]} : x;
    assign s2 = count[1] ? {fill[1:0], s1[31:2]} : s1;
    assign s4 = count[2] ? {fill[3:0], s2[31:4]} : s2;
    assign s8 = count[3] ? {fill[7:0], s4[31:8]} : s4;
    assign s16 = count[4] ? {fill, s8[31:16]} : s8;
    assign y = right ? s16 : {s16[0], s16[1], s16[2], s16[3], s16[4], s16[5], s16[6], s16[7], s16[8], s16[9], s16[10], s16[11], s16[12], s16[13], s16[14], s16[15], s16[16], s16[17], s16[18], s16[19], s16[20], s16[21], s16[22], s16[23], s16[24], s16[25], s16[26], s16[27], s16[28], s16[29], s16[30], s16[31]};
endmodule
// Two independent combinational reads and one synchronous write.
module pipe_bank (
    input wire clk, rst, we,
    input wire [4:0] waddr, raddr_a, raddr_b,
    input wire [31:0] wdata,
    output wire [31:0] rdata_a, rdata_b
);
    reg [31:0] word1, word2, word3, word4, word5, word6, word7, word8, word9, word10, word11, word12, word13, word14, word15, word16, word17, word18, word19, word20, word21, word22, word23, word24, word25, word26, word27, word28, word29, word30, word31;
    wire [31:0] word0;
    assign word0 = 32'd0;
    pipe_bank_read port_a (
        .index(raddr_a), .value(rdata_a),
        .word0(word0),
        .word1(word1),
        .word2(word2),
        .word3(word3),
        .word4(word4),
        .word5(word5),
        .word6(word6),
        .word7(word7),
        .word8(word8),
        .word9(word9),
        .word10(word10),
        .word11(word11),
        .word12(word12),
        .word13(word13),
        .word14(word14),
        .word15(word15),
        .word16(word16),
        .word17(word17),
        .word18(word18),
        .word19(word19),
        .word20(word20),
        .word21(word21),
        .word22(word22),
        .word23(word23),
        .word24(word24),
        .word25(word25),
        .word26(word26),
        .word27(word27),
        .word28(word28),
        .word29(word29),
        .word30(word30),
        .word31(word31)
    );
    pipe_bank_read port_b (
        .index(raddr_b), .value(rdata_b),
        .word0(word0),
        .word1(word1),
        .word2(word2),
        .word3(word3),
        .word4(word4),
        .word5(word5),
        .word6(word6),
        .word7(word7),
        .word8(word8),
        .word9(word9),
        .word10(word10),
        .word11(word11),
        .word12(word12),
        .word13(word13),
        .word14(word14),
        .word15(word15),
        .word16(word16),
        .word17(word17),
        .word18(word18),
        .word19(word19),
        .word20(word20),
        .word21(word21),
        .word22(word22),
        .word23(word23),
        .word24(word24),
        .word25(word25),
        .word26(word26),
        .word27(word27),
        .word28(word28),
        .word29(word29),
        .word30(word30),
        .word31(word31)
    );
    always @(posedge clk) begin
        if (rst) begin
            word1 <= 32'd0;
            word2 <= 32'd0;
            word3 <= 32'd0;
            word4 <= 32'd0;
            word5 <= 32'd0;
            word6 <= 32'd0;
            word7 <= 32'd0;
            word8 <= 32'd0;
            word9 <= 32'd0;
            word10 <= 32'd0;
            word11 <= 32'd0;
            word12 <= 32'd0;
            word13 <= 32'd0;
            word14 <= 32'd0;
            word15 <= 32'd0;
            word16 <= 32'd0;
            word17 <= 32'd0;
            word18 <= 32'd0;
            word19 <= 32'd0;
            word20 <= 32'd0;
            word21 <= 32'd0;
            word22 <= 32'd0;
            word23 <= 32'd0;
            word24 <= 32'd0;
            word25 <= 32'd0;
            word26 <= 32'd0;
            word27 <= 32'd0;
            word28 <= 32'd0;
            word29 <= 32'd0;
            word30 <= 32'd0;
            word31 <= 32'd0;
        end else begin
            word1 <= we & (waddr == 5'd1) ? wdata : word1;
            word2 <= we & (waddr == 5'd2) ? wdata : word2;
            word3 <= we & (waddr == 5'd3) ? wdata : word3;
            word4 <= we & (waddr == 5'd4) ? wdata : word4;
            word5 <= we & (waddr == 5'd5) ? wdata : word5;
            word6 <= we & (waddr == 5'd6) ? wdata : word6;
            word7 <= we & (waddr == 5'd7) ? wdata : word7;
            word8 <= we & (waddr == 5'd8) ? wdata : word8;
            word9 <= we & (waddr == 5'd9) ? wdata : word9;
            word10 <= we & (waddr == 5'd10) ? wdata : word10;
            word11 <= we & (waddr == 5'd11) ? wdata : word11;
            word12 <= we & (waddr == 5'd12) ? wdata : word12;
            word13 <= we & (waddr == 5'd13) ? wdata : word13;
            word14 <= we & (waddr == 5'd14) ? wdata : word14;
            word15 <= we & (waddr == 5'd15) ? wdata : word15;
            word16 <= we & (waddr == 5'd16) ? wdata : word16;
            word17 <= we & (waddr == 5'd17) ? wdata : word17;
            word18 <= we & (waddr == 5'd18) ? wdata : word18;
            word19 <= we & (waddr == 5'd19) ? wdata : word19;
            word20 <= we & (waddr == 5'd20) ? wdata : word20;
            word21 <= we & (waddr == 5'd21) ? wdata : word21;
            word22 <= we & (waddr == 5'd22) ? wdata : word22;
            word23 <= we & (waddr == 5'd23) ? wdata : word23;
            word24 <= we & (waddr == 5'd24) ? wdata : word24;
            word25 <= we & (waddr == 5'd25) ? wdata : word25;
            word26 <= we & (waddr == 5'd26) ? wdata : word26;
            word27 <= we & (waddr == 5'd27) ? wdata : word27;
            word28 <= we & (waddr == 5'd28) ? wdata : word28;
            word29 <= we & (waddr == 5'd29) ? wdata : word29;
            word30 <= we & (waddr == 5'd30) ? wdata : word30;
            word31 <= we & (waddr == 5'd31) ? wdata : word31;
        end
    end
endmodule

module pipe_bank_read (
    input wire [4:0] index,
    input wire [31:0] word0, word1, word2, word3, word4, word5, word6, word7, word8, word9, word10, word11, word12, word13, word14, word15, word16, word17, word18, word19, word20, word21, word22, word23, word24, word25, word26, word27, word28, word29, word30, word31,
    output wire [31:0] value
);
    wire [31:0] level0_0, level0_1, level0_2, level0_3, level0_4, level0_5, level0_6, level0_7, level0_8, level0_9, level0_10, level0_11, level0_12, level0_13, level0_14, level0_15;
    assign level0_0 = index[0] ? word1 : word0;
    assign level0_1 = index[0] ? word3 : word2;
    assign level0_2 = index[0] ? word5 : word4;
    assign level0_3 = index[0] ? word7 : word6;
    assign level0_4 = index[0] ? word9 : word8;
    assign level0_5 = index[0] ? word11 : word10;
    assign level0_6 = index[0] ? word13 : word12;
    assign level0_7 = index[0] ? word15 : word14;
    assign level0_8 = index[0] ? word17 : word16;
    assign level0_9 = index[0] ? word19 : word18;
    assign level0_10 = index[0] ? word21 : word20;
    assign level0_11 = index[0] ? word23 : word22;
    assign level0_12 = index[0] ? word25 : word24;
    assign level0_13 = index[0] ? word27 : word26;
    assign level0_14 = index[0] ? word29 : word28;
    assign level0_15 = index[0] ? word31 : word30;
    wire [31:0] level1_0, level1_1, level1_2, level1_3, level1_4, level1_5, level1_6, level1_7;
    assign level1_0 = index[1] ? level0_1 : level0_0;
    assign level1_1 = index[1] ? level0_3 : level0_2;
    assign level1_2 = index[1] ? level0_5 : level0_4;
    assign level1_3 = index[1] ? level0_7 : level0_6;
    assign level1_4 = index[1] ? level0_9 : level0_8;
    assign level1_5 = index[1] ? level0_11 : level0_10;
    assign level1_6 = index[1] ? level0_13 : level0_12;
    assign level1_7 = index[1] ? level0_15 : level0_14;
    wire [31:0] level2_0, level2_1, level2_2, level2_3;
    assign level2_0 = index[2] ? level1_1 : level1_0;
    assign level2_1 = index[2] ? level1_3 : level1_2;
    assign level2_2 = index[2] ? level1_5 : level1_4;
    assign level2_3 = index[2] ? level1_7 : level1_6;
    wire [31:0] level3_0, level3_1;
    assign level3_0 = index[3] ? level2_1 : level2_0;
    assign level3_1 = index[3] ? level2_3 : level2_2;
    assign value = index[4] ? level3_1 : level3_0;
endmodule
