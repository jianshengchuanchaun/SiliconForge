# ns, pF. Diagnostic I/O budget, propagated 100 MHz clock when present.
set_units -time ns -capacitance pF
create_clock -name core -period 10.000 [get_ports clk]
set_clock_transition 0.025 [get_clocks core]
set_clock_uncertainty -setup 0.050 [get_clocks core]
set_clock_uncertainty -hold 0.010 [get_clocks core]
set_input_transition 0.025 [get_ports {rst push pop din0 din1 din2 din3}]
set_input_delay -clock core -min 0.050 [get_ports {rst push pop din0 din1 din2 din3}]
set_input_delay -clock core -max 0.200 [get_ports {rst push pop din0 din1 din2 din3}]
set_output_delay -clock core -min -0.010 [all_outputs]
set_output_delay -clock core -max 0.200 [all_outputs]
set_load 0.002 [all_outputs]
