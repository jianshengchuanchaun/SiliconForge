// RV32I single-cycle core. Little-endian, separate zero-wait instruction
// and data ports. Present the aligned word containing addr on rdata.
// Synchronous traps hold the faulting PC and suppress memory and RF writes.
// A supervising environment can replace the instruction or assert reset.
module rv32i (
    input wire clk, rst,
    input wire [31:0] instr, rdata,
    output wire [31:0] pc, addr, wdata,
    output wire mem_we, mem_re,
    output wire [3:0] wstrb,
    output wire trap,
    output wire [3:0] cause
);
    reg [31:0] ip;
    wire [31:0] lhs, rhs, result, wb, next_pc, target, data_addr;
    wire [31:0] imm_i, imm_s, imm_b, imm_j, imm_u, plus4, opb, arith;
    wire [31:0] bitwise, shifted, load_data, jump_pc, upper_result;
    wire [19:0] sign;
    wire [6:0] opcode, upper;
    wire [4:0] rd, rs1, rs2, shift_count;
    wire shift_right, shift_signed;
    wire [2:0] fn;
    wire op, opi, ordinary, alternate, legal_alu, branch, taken;
    wire lui, auipc, jal, jalr, load, store, fence, ecall, ebreak;
    wire eq, less, less_u, diff_sign, do_sub, wr_en, bad_word, bad_half;
    wire bad_load, bad_store, bad_target, illegal, fault, transfer;
    wire [15:0] half_in;
    wire [7:0] byte_in;
    wire [3:0] byte_mask, half_mask;

    assign pc = ip;
    assign opcode = instr[6:0];
    assign upper = instr[31:25];
    assign fn = instr[14:12];
    assign rd = instr[11:7];
    assign rs1 = instr[19:15];
    assign rs2 = instr[24:20];
    assign sign = instr[31] ? 20'hfffff : 20'd0;
    assign imm_i = {sign, instr[31:20]};
    assign imm_s = {sign, instr[31:25], instr[11:7]};
    assign imm_b = {sign, instr[7], instr[30:25], instr[11:8], 1'b0};
    assign imm_j = {sign[11:0], instr[19:12], instr[20], instr[30:21], 1'b0};
    assign imm_u = {instr[31:12], 12'd0};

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
    assign ecall = instr == 32'h00000073;
    assign ebreak = instr == 32'h00100073;
    assign illegal = ~(legal_alu | lui | auipc | jal | jalr | branch | load | store | fence | ecall | ebreak);

    rv_bank registers(
        .clk(clk), .rst(rst), .we(wr_en), .waddr(rd),
        .raddr_a(rs1), .raddr_b(rs2), .wdata(wb), .rdata_a(lhs), .rdata_b(rhs)
    );

    // Difference-sign operands determine the comparison without overflow.
    assign opb = opi ? imm_i : rhs;
    assign do_sub = branch | (fn[2:1] == 2'd1) | (op & alternate);
    assign arith = do_sub ? (lhs - opb) : (lhs + opb);
    assign diff_sign = lhs[31] ^ opb[31];
    assign less = diff_sign ? lhs[31] : arith[31];
    assign less_u = diff_sign ? opb[31] : arith[31];
    assign eq = lhs == rhs;
    assign taken = (fn[2] ? (fn[1] ? less_u : less) : eq) ^ fn[0];
    assign bitwise = fn[1] ? (fn[0] ? (lhs & opb) : (lhs | opb)) : (lhs ^ opb);
    assign shift_count = opb[4:0];
    assign shift_right = fn[2];
    assign shift_signed = instr[30];
    rv_shift shifter(.a(lhs), .count(shift_count), .right(shift_right), .arith(shift_signed), .y(shifted));
    assign result = fn[1:0] == 2'd1 ? shifted :
                    fn[2] ? bitwise : fn[1] ? {31'd0, (fn[0] ? less_u : less)} : arith;
    assign upper_result = auipc ? (ip + imm_u) : imm_u;
    assign wb = (jal | jalr) ? plus4 : load ? load_data : (lui | auipc) ? upper_result : result;
    assign wr_en = legal_alu | lui | auipc | (load & ~bad_load) | ((jal | jalr) & ~bad_target);

    // External memory is word-wide with a byte address and byte enables.
    assign data_addr = lhs + (store ? imm_s : imm_i);
    assign addr = data_addr;
    assign bad_word = (fn == 3'd2) & ~(data_addr[1:0] == 2'd0);
    assign bad_half = fn[0] & data_addr[0];
    assign bad_load = load & (bad_half | bad_word);
    assign bad_store = store & (bad_half | bad_word);
    assign mem_we = store & ~bad_store & ~rst;
    assign mem_re = load & ~bad_load & ~rst;
    assign byte_mask = data_addr[1] ? (data_addr[0] ? 4'h8 : 4'h4) : (data_addr[0] ? 4'h2 : 4'h1);
    assign half_mask = data_addr[1] ? 4'hc : 4'h3;
    assign wstrb = mem_we ? (fn[1] ? 4'hf : fn[0] ? half_mask : byte_mask) : 4'h0;
    assign wdata = fn[1] ? rhs : fn[0] ? {rhs[15:0], rhs[15:0]} :
                   {rhs[7:0], rhs[7:0], rhs[7:0], rhs[7:0]};
    assign half_in = data_addr[1] ? rdata[31:16] : rdata[15:0];
    assign byte_in = data_addr[0] ? half_in[15:8] : half_in[7:0];
    assign load_data = fn[1] ? rdata :
                       fn[0] ? {((~fn[2] & half_in[15]) ? 16'hffff : 16'd0), half_in} :
                               {((~fn[2] & byte_in[7]) ? 24'hffffff : 24'd0), byte_in};

    // IALIGN=32. Test the target only for a taken transfer.
    assign plus4 = ip + 32'd4;
    assign jump_pc = ip + (jal ? imm_j : imm_b);
    assign target = jalr ? {data_addr[31:1], 1'b0} : jump_pc;
    assign transfer = jal | jalr | (branch & taken);
    assign bad_target = transfer & ~(target[1:0] == 2'd0);
    assign fault = illegal | ecall | ebreak | bad_target | bad_load | bad_store;
    assign trap = fault & ~rst;
    assign cause = trap ? (illegal ? 4'd2 : ecall ? 4'd11 : ebreak ? 4'd3 :
                          bad_load ? 4'd4 : bad_store ? 4'd6 : 4'd0) : 4'd0;
    assign next_pc = fault ? ip : transfer ? target : plus4;
    always @(posedge clk) begin
        if (rst) begin
            ip <= 32'd0;
        end else begin
            ip <= next_pc;
        end
    end
endmodule

// A single right barrel shifter implements left shifts by reversing bit order.
module rv_shift (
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
module rv_bank (
    input wire clk, rst, we,
    input wire [4:0] waddr, raddr_a, raddr_b,
    input wire [31:0] wdata,
    output wire [31:0] rdata_a, rdata_b
);
    reg [31:0] word1, word2, word3, word4, word5, word6, word7, word8, word9, word10, word11, word12, word13, word14, word15, word16, word17, word18, word19, word20, word21, word22, word23, word24, word25, word26, word27, word28, word29, word30, word31;
    wire [31:0] word0;
    assign word0 = 32'd0;
    rv_bank_read port_a (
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
    rv_bank_read port_b (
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

module rv_bank_read (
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
