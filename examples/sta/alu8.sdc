# ns, pF. Operator-selected diagnostic I/O budget and ideal clock.
set_units -time ns -capacitance pF
create_clock -name core -period 2.000
set_clock_transition 0.025 [get_clocks core]
set_clock_uncertainty -setup 0.050 [get_clocks core]
set_clock_uncertainty -hold 0.010 [get_clocks core]
set_input_transition 0.025 [get_ports {a0 a1 a2 a3 a4 a5 a6 a7 b0 b1 b2 b3 b4 b5 b6 b7 op0 op1}]
set_input_delay -clock core -min 0.050 [get_ports {a0 a1 a2 a3 a4 a5 a6 a7 b0 b1 b2 b3 b4 b5 b6 b7 op0 op1}]
set_input_delay -clock core -max 0.200 [get_ports {a0 a1 a2 a3 a4 a5 a6 a7 b0 b1 b2 b3 b4 b5 b6 b7 op0 op1}]
set_output_delay -clock core -min -0.010 [all_outputs]
set_output_delay -clock core -max 0.200 [all_outputs]
set_load 0.002 [all_outputs]
