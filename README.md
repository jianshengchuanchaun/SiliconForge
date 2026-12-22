# SiliconForge

**English** · [简体中文](README.zh-CN.md) &nbsp; | &nbsp; [Download](https://github.com/jianshengchuanchaun/SiliconForge/releases/latest) · [Builds](https://github.com/jianshengchuanchaun/SiliconForge/actions/workflows/desktop.yml) · [CLI reference](commands.json) · [Validation](VALIDATION.md) · [MIT](LICENSE)

**An AI-native GDSII viewer and layout editor for Windows and Linux, built in Rust.** Explore cell hierarchies, measure geometry and save edits to a new file. Ask one model a question, compare several models’ answers or connect an external agent through MCP. The editor works offline with no model, Python or license server required.

![Synthetic hierarchical layout with the model selector and remote access controls](docs/assistant.png)

## Open the example

Download the x86-64 archive for your platform, extract it and launch the viewer. The [demo](examples/array-core.gds) opens automatically. Drop a GDS file into the window or use **Open**. **New** creates an empty TOP cell with a 1 nm database unit (DBU).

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

Discussion uses `participants × rounds + 1` calls. Two models and two rounds make **five calls**. All five are remote with the OpenAI preset. The hybrid preset makes two local and three remote calls. Each review receives up to 2,000 characters per previous reply. A failed request ends the session. Earlier calls may still be billed.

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

**Data boundary.** Plain HTTP is limited to numeric loopback addresses. Other hosts require HTTPS and explicit permission. Remote connections honor the proxy environment. Loopback connections always bypass it. Questions and discussion replies go to the selected servers. The optional snapshot contains the cell name, top-level flag, units, counts, bounds and verification status. No file path, shapes, labels or netlist are attached. Keep proprietary information out of prompts and use trusted servers. Model output is advisory. DRC and LVS stay `NOT_RUN`.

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

- By default the agent can use `layout_summary`, `cell_summary` and `preview_box`. Ask it to preview a rectangle in ARRAY_CORE and compare before and after counts. The agent receives tool results, so only connect a host trusted with that data.
- Add `--output NEW.gds` to expose `save_box`. Each operation starts from the original snapshot. Saving creates one new copy with one box and refuses overwrite. Tool arguments cannot choose file paths.
- Add `--config ai.json` for `ai_consult`. Adding `--allow-remote` also permits remote model requests for the whole server session. The host controls when and how often it calls these tools.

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

The reader supports v600 with positive normalized REAL8 units and printable ASCII names. It preserves timestamps, units, layers, datatypes and ordered property pairs including repeated attributes.

- **BOUNDARY** · One closed XY contour, including concave polygons and sloped edges. Rectangles are stored separately. No complete self-intersection or hole checks.
- **PATH / TEXT** · Paths have at least two points. Signed widths and end types 0, 1, 2 and 4 are preserved. Text keeps alignment, transforms and ASCII or valid UTF-8 content without embedded NUL.
- **SREF / AREF** · Relative rotation, X reflection, positive uniform scaling and translation. Nested and skewed arrays retain endpoints and support 1–32767 rows or columns.

Output can reorder records and normalize rectangle corners. Absolute transform flags, ELFLAGS, PLEX, BOX, NODE, split XY and trailing padding are rejected. Text, path joins and oblique edges are visual approximations. Estimated bounds carry `bbox_estimated`. Traversal limits can truncate the preview with a warning. Saving uses the full design. Whole-file snapshots favor small and medium examples. Full-chip compatibility, OASIS, DRC and LVS are outside the tested scope.

## Build and verify

Use stable Rust and a native linker. On Windows install MSVC C++ Build Tools. On Ubuntu install the development packages listed in the [workflow](https://github.com/jianshengchuanchaun/SiliconForge/blob/main/.github/workflows/desktop.yml), including `libssl-dev` and `pkg-config`.

```sh
cargo build --workspace --release --locked
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build -p sf-cli --locked
python scripts/verify_ai.py
python -m pip install klayout==0.30.14
python scripts/verify_klayout.py
```

The Python 3.12 AI check uses loopback fixtures. The independent KLayout check compares five synthetic layouts and an edit. See [architecture](ARCHITECTURE.md), [validation](VALIDATION.md) and [roadmap](ROADMAP.md) in Chinese. Source and original samples are [MIT licensed](LICENSE). External tools, models and libraries retain their own licenses.
