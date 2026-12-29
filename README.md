# SiliconForge Studio

**v0.25.0** · [Multi-strategy ECO and layout comparison](docs/agent-center.md#v0250) · Rank three isolated implementations using worst-case timing, physical checks and area. Review changes directly on the layout. [External RC workflow](docs/extractor.md)

[Studio workspace](docs/studio.md) · [Design system](DESIGN.md) · Ctrl+K searches tools and projects. Ctrl+B toggles the sidebar.

**English** · [简体中文](README.zh-CN.md) &nbsp; | &nbsp; [Download](https://github.com/jianshengchuanchaun/SiliconForge/releases/latest) · [Builds](https://github.com/jianshengchuanchaun/SiliconForge/actions/workflows/desktop.yml) · [CLI reference](commands.json) · [Validation](VALIDATION.md) · [MIT](LICENSE)

**Studio v0.23** adds an [Agent Center](docs/agent-center.md). Connect a local Codex CLI, a managed Qwen model or a Chat Completions API. Preview a Chinese or English task and follow the stage decisions, database revisions and checks. The managed Codex + Qwen path runs inference locally. Remote review requires a separate grant for the displayed plan summary.

**Studio v0.22** brings RTL, gate and SDF simulations, two formal proofs, STA and physical reports into the verification manager. Generate a self-checking testbench for the bundled reference designs, follow failures to the RTL and layout, then reproduce and recheck supported repairs in a separate database. [Run the verification workflow](docs/verification.md).

**Studio v0.21** adds live Verilog diagnostics, syntax highlighting and a waveform viewer. Simulate an unsaved draft, compare gates and RTL on the same vectors, then prove the synthesized and routed designs separately. [Try the six-cycle counter or the RV32I reference trace](docs/logic.md). The Rust editor runs offline. Simulation and proofs require Python, Yosys and the solver packages described in the guide.

**Studio v0.20** adds a [five-stage RV32I pipeline](examples/rv32pipe/README.md), a [MiniSoC simulation](examples/minisoc/README.md), register data-pin delay chains and weighted regional placement. The verification manager accepts [per-corner SPEF](docs/backannotation.md) and [per-contact power models](docs/power.md). [Resource budgeting](docs/extractor.md) checks a licensed Linux worker before extraction. Internal SPEF replay stays separate from independently extracted timing. One local pipeline run met 100 MHz using estimated post-fill RC. Independent extraction and timing validation are still pending. No tapeout approval is implied.

**Studio v0.19** adds congestion-aware routing, short-path placement, a [40-instruction RV32I core](examples/rv32i/README.md), and separate checks for RTL equivalence, static IR drop and electromigration. The verification manager can import a licensed extractor's RC inventory. The default timing flow uses the internal post-fill estimate. Agents can request one pinned analysis or prepare an isolated change through MCP, including an approved pin-access repair for matched via markers. [Analysis guide](docs/analyses.md) · [Power assumptions](docs/power.md)

**Studio v0.18** supports timing-driven placement and routing, drive-strength changes, paired inverter insertion and post-fill RC estimation. In **自动修复与时序收敛**, extract from the checked stream, inspect corner-specific slew and load failures, then try a repair on a copy. The original timing report and the physical verification receipt remain intact. A fresh fill and verification run is required to evaluate a proposed change. [Post-fill workflow](docs/closure.md)

**Studio v0.17** adds a verification manager, bounded timing search and checked repair attempts. Use **验证管理器** to review local evidence or sample an explicitly selected lab job. **自动修复与时序收敛** compares candidates against the original constraints. Physical retries need a trusted adapter and a separate authorization. Switch between light and dark on the home screen. [Workflow and limitations](docs/closure.md)

Studio starts in the workbench. Select a recent project and a design tool, or click **示例工程** for the bundled pipeline. **工程师模式** runs one stage at a time. **Agent 模式** can run the local chain through GDS and optional STA. Click **验证本轮版图** to inspect the new layout separately from historical checks. [Workbench guide](docs/studio.md)

**SiliconForge brings digital implementation, layout editing, physical verification and human review into one Rust workspace.** An agent can place a mapped netlist, route signals, write hierarchical GDSII and submit the layout directly to a licensed Calibre installation. Review violations on the layout. The editor and implementation example run offline on Windows and Linux. Models are optional.

For measured hold violations, `siliconforge db tune-hold DB NEW_DIR 4` tries one inverter pair on up to four data ports in an isolated project. It reruns implementation and checks every timing corner before recommending any change. See [timing feedback](docs/digital.md).

In v0.15, open **Backend → RTL flow → Pipelined ALU** to try hierarchical Verilog, multi-level clock trees and row-panel routing with synthetic cells. In **Design DB**, follow **RTL tree**, clock branches and critical paths. Use `db explore` to compare implementation choices with fixed timing constraints. The repository also includes RTL for a dual-read 32 × 32 register file, a 16 × 32 synchronous FIFO and a ten-instruction RV32I subset. Physical signoff requires a separately configured process kit and checker. [Examples and scope](docs/digital.md) · [Architecture and references](ARCHITECTURE.md)

Choose **8-bit counter** to synthesize a synchronous counter, check every next state, place alternating rows, connect two power rings and four stripes, and write hierarchical GDS. The offline example uses synthetic cells. An operator-configured process adapter runs density fill and DRC, LVS and ERC on a licensed host. Select **Review** on each trial to inspect its layout. [Counter guide and validation scope](docs/counter.md)

Open **Backend → Standard-cell row** to run a pinned row project, then open any trial in Review. A checked row can use periodic well taps, explicit end cells, exact spacer packing, stitched power rails and density tiles. The agent checks DRC, LVS and ERC separately. [Offline demo and verification guide](docs/rows.md)

![Synthetic hierarchical layout with the model selector and remote access controls](docs/assistant.png)

## Clocked digital designs

In **Backend → RTL flow**, choose the 32-bit ALU, 4 × 4-bit register file or synchronous FIFO. Inspect global placement and routing, clock banks, SPEF and corner-specific setup and hold results in the same database. These small examples use synthetic cells. See [digital workflow](docs/digital.md) for limits and [implementation references](ARCHITECTURE.md) for provenance.

## Resume a design across agents

**Backend → Design DB** shows the current revision and links between ports, nets, pins, placed cells, routed metal and verified markers. The synchronous counter pipeline commits synthesis, placement, routing and GDS export separately. Each new MCP session can inspect an existing revision. The host may grant one next step with a matching revision digest. [Run the offline handoff demo](docs/database.md)

## Open the example

Download the x86-64 archive for your platform, extract it and launch the viewer. Open **版图编辑 → Demo** for the [sample layout](examples/array-core.gds). Drop a GDS file into the window or use **打开工程**. **New** creates an empty TOP cell with a 1 nm database unit (DBU).

- **Windows** · Double-click `siliconforge-viewer.exe`. Use `siliconforge.exe` in a terminal.
- **Linux** · Run `./siliconforge-viewer` on Ubuntu 24.04 or a compatible desktop with OpenGL and X11 or Wayland. File dialogs use [XDG Desktop Portal](https://docs.rs/rfd/0.15.4/rfd/). Install Noto Sans CJK for Chinese text.

## Choose how to use AI

Click **AI** in the toolbar. Choose a preset or use **Load profile** to open a trusted JSON file. Review the model, destination and request count. Enter a question and click **Ask**. Each question starts a new session.

| Setup | Basic task | Complex task | Profile |
| --- | --- | --- | --- |
| One local model | local-small | local-small | [ai.single.json](examples/ai.single.json) |
| Local pair | local-small | local-large | [ai.example.json](examples/ai.example.json) |
| OpenAI | gpt-5.4-mini | gpt-5.4 | [ai.cloud.json](examples/ai.cloud.json) |
| OpenAI + local | local-small | gpt-5.4 | [ai.openai.json](examples/ai.openai.json) |

**Try it on the demo.** Enable **Include cell summary** and ask “How many rectangles and paths are in this cell?” The reference counts for ARRAY_CORE are 807 rectangles and 17 paths. Then try “Review whether these counts establish a DRC result.” Auto sends the second question to the complex model. Check model answers against the source data.

| Mode | What happens |
| --- | --- |
| Single | Pick one configured model. One request. |
| Auto | Choose once by prompt length and English or Chinese keywords. Short prompts go to the basic model unless a keyword matches. |
| Basic / Complex | Override Auto and use the corresponding model directly. |
| Discuss | Each participant answers independently. In later rounds each reviews the previous round. The moderator then summarizes agreements, differences and next checks. Expand **Model replies** to inspect the discussion. |

**Geometry review.** Select **Discuss** and enable **Include cell summary**. The first round sees the original counts and DBU bounds only. SiliconForge compares numeric claims, independently recomputes dimensions, local and recursive counts on the frozen cell, then sends the evidence to every reviewer and the moderator. The feedback includes local counts and dimensions. The engine checks initial agreement too. Model prose and DRC/LVS claims cannot override engine facts. The `geometry_review` field records every comparison. A missing value or a persistent contradiction keeps review unresolved. Estimates cannot certify exact dimensions.

Discussion uses `participants × rounds + 1` calls. A cell-backed discussion uses at least two rounds even if configured for one. Two models and two rounds make **five calls**. All five are remote with the OpenAI preset. The hybrid preset makes two local and three remote calls. Each review receives up to 2,000 characters per previous reply. A failed request ends the session. Earlier calls may still be billed.

### OpenAI API and subscription credits

1. Eligible Pro and Business subscribers can [claim API credits](https://help.openai.com/en/articles/20001626-api-credits-benefit-for-eligible-chatgpt-subscriptions) and link one API organization. Check the balance under API Platform billing. Plus does not include this benefit. Paid balances can be used after promotional credits run out.
2. Create a [project API key](https://platform.openai.com/api-keys) in that organization. Set `OPENAI_API_KEY` in the environment before starting the program. Keep the value out of profiles, commands, screenshots and Git. Signing in to ChatGPT or Codex alone does not provide the key.
3. Choose **OpenAI** or **OpenAI + local**. Check **Allow remote access for this question** to send a request. Access resets after sending. Choose models available to your project. The templates use [GPT-5.4 mini](https://developers.openai.com/api/docs/models/gpt-5.4-mini) and [GPT-5.4](https://developers.openai.com/api/docs/models/gpt-5.4).

In PowerShell 7, run these commands from the extracted folder to supply the key for this session without placing its value in command history.

```powershell
$env:OPENAI_API_KEY = Read-Host -MaskInput "OpenAI API key"
.\siliconforge-viewer.exe --ai-config examples/ai.cloud.json
```

### Local servers and custom models

Start your own servers with a non-streaming [Chat Completions](https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create) endpoint. The examples expect `local-small` at `127.0.0.1:8081` and `local-large` at `127.0.0.1:8082`. Models and servers are separate downloads. One server is enough for the single profile. Copy a template to `ai.json` and edit these settings.

- Each entry needs an `id`, the server’s `model` name and a full `endpoint` URL. Optional `role` sets a short instruction. Optional `key_env` names an `SF_*_KEY` environment variable. `OPENAI_API_KEY` is reserved for the official OpenAI endpoint.
- Set `default`, `basic`, `complex`, `participants` (2–6 for discussion), `moderator` and `rounds` (1–3). Set `complex_chars` (default 240) and add `complex_keywords` for automatic routing. `max_tokens` and `timeout_secs` apply to each request.

**Data boundary.** Plain HTTP is limited to numeric loopback addresses. Other hosts require HTTPS and explicit permission. Remote connections honor the proxy environment. Loopback connections always bypass it. Questions and discussion replies go to the selected servers. The optional snapshot contains the cell name, top-level flag, units, counts, bounds and verification status. No file path, shapes, labels or netlist are attached. Keep proprietary information out of prompts and use trusted servers. Model output is advisory. Model consultations leave DRC and LVS at `NOT_RUN`.

## Command line

Run inside the extracted folder. On Windows use `.\siliconforge.exe` in place of `./siliconforge`. The first command validates the profile offline. Only pass `--allow-remote` when you intend to contact a remote endpoint.

```sh
./siliconforge ai check examples/ai.cloud.json
./siliconforge ai examples/ai.single.json single "Explain DBU"
./siliconforge ai examples/ai.example.json auto "Count rectangles" --layout examples/array-core.gds --cell ARRAY_CORE
./siliconforge ai examples/ai.example.json discuss "Review available evidence" --layout examples/array-core.gds --cell ARRAY_CORE
./siliconforge ai examples/ai.cloud.json single "Explain SREF" --model mini --allow-remote
./siliconforge ai examples/ai.openai.json complex "Plan a hierarchy review" --allow-remote
```

Model responses include the route, per-call output, elapsed time and token counts when supplied by the provider. The layout commands below work offline.

```sh
./siliconforge inspect examples/matrix.gds
./siliconforge inspect --details examples/tagged.gds
./siliconforge roundtrip examples/matrix.gds matrix-copy.gds
./siliconforge add-box examples/tagged.gds edited.gds MARK 44 8 -10 -15 50 65
```

`add-box` takes the source, a new path, cell, layer, datatype and minimum and maximum XY pairs in integer DBU. Local counts cover one cell. Occurrences include descendants. Use `--details` for local geometry. CLI errors produce JSON on stderr and a nonzero exit code.

## Connect an agent

Configure an [MCP stdio](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) client with the CLI and one approved input file. For example, in [Codex](https://developers.openai.com/codex/mcp/) use absolute paths on your computer.

```sh
codex mcp add siliconforge -- /path/to/siliconforge mcp /path/to/examples/array-core.gds
```

- By default the agent can use `layout_summary`, `cell_summary`, `preview_box`, `verify_geometry` and `review_status`. Ask it to preview a rectangle in ARRAY_CORE and compare before and after counts. The agent receives tool results, so only connect a host trusted with that data.
- Add `--output NEW.gds` to expose `save_box`. Each operation starts from the original snapshot. Saving creates one new copy with one box and refuses overwrite. Tool arguments cannot choose file paths.
- Add `--config ai.json` for `ai_consult`. Adding `--allow-remote` also permits remote model requests for the whole server session. The host controls when and how often it calls these tools.

### One workspace for placement and verification

Select **Backend → Try routed example**, choose an output parent, then **Place, route & write GDS → View routed GDS**. The synthetic adder has 10 instances and 38 terminals on 15 signal nets. **Open project…** accepts a mapped Verilog netlist, LEF, cell GDS, routing parameters and a stream map. **Placement only** retains the DEF preview workflow.

```text
siliconforge implement examples/physical/project.json new-run
siliconforge mcp --project examples/physical/project.json agent-run
siliconforge compare-drc OLD_RUN NEW_RUN
```

Call `run_backend` in a project session to create and inspect the GDS. On a physical project with an approved profile, the agent can request `pdk_check`, `run_drc`, `run_lvs` and `review_status`. In **Review → Compare DRC runs…**, compare full-chip runs with matching process settings. Review removed, added and retained markers. Waiver nominations stay pending. See [implementation, revision profiles and controlled retries](docs/implementation.md) in Chinese.

**Open physical GDS for DRC / LVS…** selects existing GDSII and a matching, trusted verification profile. The licensed Calibre flow reads the stream directly. No Virtuoso database import is needed. LVS also requires the matching reference netlist. In **Review**, open a verified run, then click **Locate DRC markers…** or a frequent rule. Choose a rule or a coordinate in the sidebar. The viewer centers and outlines the original polygon or edge pair. Search, step through results and use **Focus** to return to a selected marker. Input hashes, primary and result count must match. Unsupported coordinate transforms are rejected.

### Large GDS layouts and the PDK window

Open a hierarchical GDS and press **F** to fit the die. SiliconForge builds a spatial index in the background and reuses repeated cells in the overview. Wheel zoom follows the pointer. Drag with the middle or right button to pan. **Children** lists direct instances by master with placement counts. Use **Back** or **Backspace** to restore the previous view. Use **Solo** to inspect a layer.

Open **PDK** or **Review → PDK & run checks…** and load a trusted `profile.json` or its directory. For a read-only inspection use **Layer map…** to load a four-column Stream map directly. It shows coverage and layer names without enabling checks. Check the top, process revision, stack and layer coverage. Enter an authorized SSH host and choose **Run DRC**, **Run LVS** or **Run both**. Full-chip checks require an installed private runner. Use **Choose netlist…** for a matching self-contained CDL/SPICE reference. With no source the agent can still run DRC. Open the local run in **Review** to check the report and record a decision. See [profile formats and setup](docs/signoff.md).

### Calibre and controlled repairs

With a licensed EDA host and a trusted [private process profile](docs/signoff.md), use `pdk-check` to check inputs or `signoff` for an isolated cell or a pinned full-chip input. Bind `--signoff-profile FILE` to enable `pdk_check`, `run_drc`, `run_lvs` and `run_signoff` over MCP. LVS tools require a reference. For isolated cells, adding `--allow-repair` enables `repair_and_verify`. The worker checks the input and reference, edits one permitted metal rectangle in a new file and reruns both checks. Python is required for this optional integration. Keep proprietary assets on authorized hosts.

A restored baseline can still have violations. In **Review → Open run…**, open the saved `result.json` alongside the matching layout to compare all three stages. The viewer checks SHA-256 digests of the layout and reports. Confirm provenance and review ERC separately. Only a person can record a review decision. No tool grants release approval.

### Agent checks and human review

Use `verify_geometry` with a cell name and `review_status` with no arguments. The latter reports missing evidence by default. In a configured session it shows the most recent input verdicts and a separate candidate result. Add `--layermap FILE` at MCP startup to enable the read-only `check_layers` tool. It checks numeric layer and type pairs only. The layer map stays local. For external agents, connect only hosts authorized to see the loaded design.

```sh
./siliconforge verify-geometry examples/array-core.gds ARRAY_CORE
./siliconforge review-status examples/array-core.gds
./siliconforge check-layers examples/array-core.gds /path/to/stream.layermap
```

The CLI also accepts `-` to read the four-column Stream map (layer name, purpose, layer number, type) from standard input. In the viewer click **Review** to open local DRC and LVS text reports up to 1 MiB each. Hash-checked reports opened through a run support up to 64 MiB each. Confirm report provenance manually. Export a human decision to proceed to the next check or request changes. Report contents stay out of model requests. This decision never grants signoff.

## Editor controls

| Action | Controls |
| --- | --- |
| Navigate | Scroll to zoom, drag with middle or right mouse to pan. H enables left-button panning. F fits the view. G toggles the grid. |
| Hierarchy | Filter cells in the sidebar. Press V to select. Double-click a reference or press Enter to enter a child. Child edits affect all placements. |
| Layers | Toggle visibility, click swatches for colors and layer numbers to set the drawing layer. Solo isolates it. All restores visibility. + sets layer and datatype. |
| Measure and draw | R measures between two points. Esc clears. B draws a rectangle from opposite corners. Snap sets the step in DBU. |
| Edit | Select, press M and click a reference point and destination. Delete removes the selection. An array moves or deletes as a unit. |
| History and save | Ctrl+Z undoes. Ctrl+Y or Ctrl+Shift+Z redoes. Ctrl+S writes a new file after an in-memory round trip. |

## GDSII scope and limits

The reader accepts GDSII HEADER values 600 and 5 with positive normalized REAL8 units and printable ASCII names. It preserves timestamps, units, layers, datatypes and ordered property pairs including repeated attributes.

- **BOUNDARY** · One closed XY contour, including concave polygons and sloped edges. Rectangles are stored separately. No complete self-intersection or hole checks.
- **PATH / TEXT** · Paths have at least two points. Signed widths and end types 0, 1, 2 and 4 are preserved. Text keeps alignment, transforms and ASCII or valid UTF-8 content without embedded NUL.
- **SREF / AREF** · Relative rotation, X reflection, positive uniform scaling and translation. Nested and skewed arrays retain endpoints and support 1–32767 rows or columns.

Output can reorder records and normalize rectangle corners. Absolute transform flags, ELFLAGS, PLEX, BOX, NODE, split XY and arbitrary trailing data are rejected. Both HEADER 5 and 600 support a zero-filled final 2048-byte block, with less than one block of padding. Text, path joins and oblique edges are visual approximations. Estimated bounds carry `bbox_estimated`. Traversal limits can truncate the preview with a warning. Saving uses the full design. Whole-file snapshots favor small and medium examples. Dense views use level of detail (LOD) with raster previews and indexed vector detail. The overview can merge subpixel shapes. The tested Calibre setups cover selected cells and a private hierarchical flow. An isolated cell supports one bounded metal edit. An explicitly authorized hierarchical block can retry grid alignment and supply port promotion based on checker evidence. General RTL synthesis, clock tree generation, chip-wide power routing, timing closure and OASIS remain open.

## Build and verify

Use stable Rust and a native linker. On Windows install MSVC C++ Build Tools. On Ubuntu install the development packages listed in the [workflow](https://github.com/jianshengchuanchaun/SiliconForge/blob/main/.github/workflows/desktop.yml), including `libssl-dev` and `pkg-config`.

```sh
cargo build --workspace --release --locked
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --locked
python -B scripts/verify_backend.py
python -B scripts/verify_signoff.py
python -B -m unittest discover -s scripts -p "test_sf_*.py"
python scripts/verify_ai.py
python -m pip install klayout==0.30.14
python scripts/verify_klayout.py
```

The Python 3.12 AI check uses loopback fixtures. The independent KLayout check compares five synthetic layouts and an edit. See [architecture](ARCHITECTURE.md), [validation](VALIDATION.md) and [roadmap](ROADMAP.md) in Chinese. Source and original samples are [MIT licensed](LICENSE). External tools, models and libraries retain their own licenses.
