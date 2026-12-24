// Unsigned modulo-256 arithmetic and bitwise logic.
module alu8 (
    input wire [7:0] a,
    input wire [7:0] b,
    input wire [1:0] op,
    output wire [7:0] y
);
    assign y = op[1] ? (op[0] ? (a ^ b) : (a & b))
                     : (op[0] ? (a - b) : (a + b));
endmodule
