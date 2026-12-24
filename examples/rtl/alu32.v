// Modulo 2^32 addition, subtraction, bitwise AND and XOR.
module alu32 (
    input wire [31:0] a, b,
    input wire [1:0] op,
    output wire [31:0] y
);
    assign y = op[1] ? (op[0] ? (a ^ b) : (a & b))
                     : (op[0] ? (a - b) : (a + b));
endmodule
