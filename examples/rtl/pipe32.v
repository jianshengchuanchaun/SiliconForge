// Inputs are captured at edge N. The corresponding result is visible at N+1.
module pipe32 (
    input wire clk, rst,
    input wire [31:0] a, b,
    input wire [1:0] op,
    output wire [31:0] y
);
    reg [31:0] lhs, rhs;
    reg [1:0] operation;
    reg [31:0] result;
    wire [31:0] value;
    pipe_execute execute(.a(lhs), .b(rhs), .op(operation), .y(value));
    assign y = result;
    always @(posedge clk) begin
        if (rst) begin
            lhs <= 32'd0;
            rhs <= 32'd0;
            operation <= 2'd0;
            result <= 32'd0;
        end else begin
            lhs <= a;
            rhs <= b;
            operation <= op;
            result <= value;
        end
    end
endmodule

module pipe_execute (
    input wire [31:0] a, b,
    input wire [1:0] op,
    output wire [31:0] y
);
    wire [31:0] arithmetic;
    wire [31:0] logical;
    pipe_arithmetic math(.a(a), .b(b), .op(op), .y(arithmetic));
    assign logical = op[0] ? (a ^ b) : (a & b);
    assign y = op[1] ? logical : arithmetic;
endmodule

module pipe_arithmetic (
    input wire [31:0] a, b,
    input wire [1:0] op,
    output wire [31:0] y
);
    assign y = op[0] ? (a - b) : (a + b);
endmodule
