// A shared expression feeds a data result and an independent flag.
module select4 (
    input wire [3:0] a, b,
    input wire sel,
    output wire [3:0] y,
    output wire equal
);
    wire [3:0] diff;
    wire [3:0] sum;
    assign y = sel ? sum : diff;
    assign equal = diff == 4'b0000;
    assign sum = a + b;
    assign diff = a ^ b;
endmodule
