# Performance

[简体中文](Performance-History-zh-CN)

**SonicTerm is the terminal to beat.** It leads every terminal we measured on a Mac and on Windows, in our own
benchmark and in the ones that kitty and Alacritty wrote. You can run all three yourself:

| Benchmark | Script | Who wrote it | SonicTerm on a Mac | SonicTerm on Windows |
| --- | --- | --- | --- | --- |
| [Ours](#results) | [`scripts/terminal-compare.py`](https://github.com/D0n9X1n/SonicTerm/blob/main/scripts/terminal-compare.py) | SonicTerm | best in 15 of 18 | best in 13 of 18 |
| [kitty's](#in-kittys-and-alacrittys-own-benchmarks) | [`kitten __benchmark__`](https://sw.kovidgoyal.net/kitty/performance/) | kitty | best in 5 of 6 | best in 5 of 6 |
| [Alacritty's](#in-kittys-and-alacrittys-own-benchmarks) | [`vtebench`](https://github.com/alacritty/vtebench) | Alacritty | best in 9 of 12 | best in 12 of 12, one shared |

[`scripts/upstream-bench.py`](https://github.com/D0n9X1n/SonicTerm/blob/main/scripts/upstream-bench.py) starts kitty's and Alacritty's benchmarks and changes
neither. Everything ran on GitHub-hosted machines. On each of them every terminal ran the same cases with the
same grid and the same font. Our own benchmark also sends every terminal the same bytes.

## Results

These are the numbers of our own script, `scripts/terminal-compare.py`.

🟢 marks the best median in a row. The range of the rounds in which every terminal finished is in brackets. Compare numbers within one
table only, because the machines differ.

Both tables come from five rounds of a hosted trial of 1.6.9, built just before its release. Every round
counted. [What the rows mean](#what-the-rows-mean) describes each row.

### On Windows, without a GPU

From [this pipeline run](https://github.com/D0n9X1n/SonicTerm/actions/runs/52900269735), job `Trial windows`.

| | SonicTerm 1.6.9 | Windows Terminal 1.25 | WezTerm 20240203 | Rio 0.6.0 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **187** (181–320) | 364 (357–413) | 326 (309–333) | 334 (319–724) |
| Idle query reply, p50 (ms) | 0.213 (0.208–0.22) | 0.222 (0.213–0.235) | 🟢 **0.211** (0.191–0.245) | 0.321 (0.297–0.371) |
| Idle query reply, p99 (ms) | 🟢 **0.367** (0.325–0.387) | 0.418 (0.318–0.477) | 0.574 (0.472–0.649) | 12.9 (12.8–13.2) |
| Output speed, plain (MiB/s) | 🟢 **122** (119–128) | 107 (102–111) | 3.26 (3.01–3.29) | 59.4 (54.9–60.9) |
| Output speed, color (MiB/s) | 🟢 **49.2** (48.1–54.6) | 38.7 (37.2–40.4) | 4.24 (4.18–4.39) | 27.9 (27.3–30.1) |
| Output speed, unicode (MiB/s) | 97.1 (85.4–102) | 🟢 **102** (98.3–106) | 3.76 (3.66–3.78) | 51.3 (49.3–104) |
| Output speed, wrapped (MiB/s) | 193 (190–198) | 🟢 **196** (191–207) | 5.6 (5.46–5.85) | 118 (113–208) |
| Output speed, screen (MiB/s) | 🟢 **107** (105–109) | 85.7 (82.5–89.8) | 14.1 (13.8–14.4) | 52.7 (52.4–108) |
| Output speed, fullscreen (MiB/s) | 🟢 **134** (130–136) | 114 (111–119) | 3.83 (3.66–3.92) | 62.6 (61–121) |
| Output speed, region (MiB/s) | 🟢 **36.9** (36–37.7) | 28.5 (26.2–29.3) | 4.01 (3.97–4.13) | 18.3 (17–19.1) |
| Output speed, controls (MiB/s) | 🟢 **31.5** (30.6–32.1) | 23.8 (23–24.2) | 5.7 (5.66–5.89) | 15.2 (12.8–16.5) |
| Output speed, combining (MiB/s) | 70 (67.4–73.8) | 🟢 **90.2** (85.2–97.5) | 7.05 (6.73–7.08) | 27.2 (26.3–28.1) |
| Output speed, strings (MiB/s) | 🟢 **70.8** (69.2–72.3) | 57.8 (56.6–59.9) | 39.3 (39.1–40.3) | 46.7 (44.5–48.5) |
| Output speed, images (MiB/s) | 🟢 **103** (102–104) | 77.2 (75.8–79.3) | 52.8 (49.2–54.3) | 90 (84.4–97.6) |
| CPU per MiB of output (ms) | 🟢 **11.1** (10.5–11.3) | 23.6 (22.1–24) | 466 (458–472) | 64.1 (48.1–67.9) |
| Idle CPU (%) | 🟢 **0** (0–0.0781) | 4.14 (3.75–4.53) | 5.39 (5.15–5.47) | 0.703 (0.469–0.937) |
| Memory after the run (MiB) | 28.8 (27.7–30.6) | 🟢 **25.9** (25.6–31.5) | 524 (467–541) | 384 (378–395) |
| Lifetime peak memory (MiB) | 🟢 **32.1** (31.1–34.1) | 35 (34.8–36.7) | 534 (472–543) | 447 (444–449) |

**SonicTerm is best in 13 of the 18 rows.** It starts a program first, prints fastest in eight of the eleven
cases, uses the least CPU both while printing and while idle, and has the lowest peak memory.

- **Letters with accents:** second. Windows Terminal reads `combining` 29% faster.
- **Unicode text:** second. Windows Terminal is ahead by 5%.
- **Wrapped lines:** second. Windows Terminal is ahead by 2%, and the ranges overlap.
- **Answers:** SonicTerm is first at p99. At p50 it is second: the ranges overlap, and WezTerm is
  ahead by 0.002 ms.
- **Memory after the run:** second. Windows Terminal holds 2.9 MiB less.
- **WezTerm and Rio:** here the processor stands in for the missing GPU, which is a likely reason for their
  low output speed. These numbers do not show how they do on a computer with a GPU.

### On a Mac

From [this pipeline run](https://github.com/D0n9X1n/SonicTerm/actions/runs/52900269735), job `Trial macos`.

| | SonicTerm 1.6.9 | Ghostty 1.4.0 | Alacritty 0.17.0 | WezTerm 20240203 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **257** (227–1160) | 571 (429–1140) | 511 (358–932) | 354 (333–590) |
| Idle query reply, p50 (ms) | 🟢 **0.149** (0.138–0.154) | 0.213 (0.187–0.235) | 0.252 (0.24–0.266) | 23.8 (21.8–24) |
| Idle query reply, p99 (ms) | 🟢 **0.412** (0.319–1.48) | 0.811 (0.56–1.96) | 2.13 (1.21–4.08) | 31.7 (31.6–32.1) |
| Output speed, plain (MiB/s) | 🟢 **89.8** (63.3–97.4) | 86.4 (67.6–95.4) | 40.6 (33.2–50.9) | 20.3 (17.3–22.4) |
| Output speed, color (MiB/s) | 🟢 **81.3** (40.8–93.8) | 80.7 (58.1–84.7) | 43.1 (40.1–51.3) | 30.1 (27.7–33.3) |
| Output speed, unicode (MiB/s) | 🟢 **77.9** (57.6–83.1) | 77.9 (57.5–93.8) | 42.7 (39.5–46.3) | 22.7 (21.2–23.6) |
| Output speed, wrapped (MiB/s) | 71.4 (60.8–104) | 🟢 **75.8** (59.9–104) | 40.5 (31.8–49.6) | 19.6 (19.3–23.5) |
| Output speed, screen (MiB/s) | 🟢 **84.7** (66.8–107) | 78.1 (62.5–85.5) | 42.2 (40.6–42.8) | 13.1 (11.4–15.3) |
| Output speed, fullscreen (MiB/s) | 🟢 **95** (81.9–122) | 66.7 (64.2–98.6) | 44.6 (40.7–54.1) | 19.4 (15.2–23) |
| Output speed, region (MiB/s) | 🟢 **89.4** (82–127) | 75.2 (62.4–98.7) | 42.1 (39.3–52.1) | 19.6 (14.6–21.7) |
| Output speed, controls (MiB/s) | 🟢 **83.9** (82.2–135) | 67.2 (57.9–89.7) | 39.9 (32.9–47.1) | 8.9 (8.35–11.5) |
| Output speed, combining (MiB/s) | 🟢 **62.5** (54.1–96.5) | 14.1 (11.5–16.1) | 19.7 (19.1–21) | 25 (21.5–27.1) |
| Output speed, strings (MiB/s) | 🟢 **111** (99.9–150) | 79.2 (71.1–117) | 22.6 (20.4–27.1) | 54.8 (51.4–61.3) |
| Output speed, images (MiB/s) | 🟢 **127** (91.6–147) | 84.7 (69–125) | 46.3 (45–54.3) | 49.4 (32.7–53.9) |
| CPU per MiB of output (ms) | 🟢 **19** (17.7–21.2) | 31.1 (26.1–37.3) | 40.4 (37–40.7) | 67.2 (59.9–77.3) |
| Idle CPU (%) | 0.656 (0.494–0.696) | 🟢 **0.383** (0.268–0.431) | 0.635 (0.622–0.766) | 1.08 (0.874–1.3) |
| Memory after the run (MiB) | 48 (44.4–49.9) | 🟢 **45.7** (45–56.4) | 54.8 (54.5–55) | 71.9 (68.8–74.2) |
| Lifetime peak memory (MiB) | 🟢 **51.9** (49.6–54.9) | 110 (63.6–110) | 89.2 (88.9–89.5) | 88.1 (81.6–91.7) |

**SonicTerm is best in 15 of the 18 rows.** It starts a program first, prints fastest in ten of the eleven
cases, uses the least CPU for them, gives the quickest answers, and has the lowest peak memory.

- **Ranges:** a hosted Mac is a small, shared virtual machine, so runs differ a lot and most ranges
  overlap. A close row, such as `unicode` or `color`, can turn out the other way in a single run.
- **Wrapped lines:** second. Ghostty is ahead by 6%, and the ranges overlap.
- **Letters with accents:** SonicTerm reads `combining` two and a half times as fast as WezTerm, the next one.
- **Idle CPU:** behind Ghostty and, by a little, Alacritty, and ahead of WezTerm. Once its cursor rests, SonicTerm uses less
  than any of them: 0% at the median.
- **Memory after the run:** second. Ghostty holds 5% less.

## In kitty's and Alacritty's own benchmarks

kitty and Alacritty each publish a benchmark for terminals. SonicTerm wins both, unchanged, on both systems:
it is best in 17 of the 18 tests on Windows, one of them shared, and in 14 of the 18 on a Mac.

kitty's script, `kitten __benchmark__`, counts how much a terminal reads, in MiB/s, which it labels MB/s, so more is better. Alacritty's
script, `vtebench`, counts milliseconds for each sample, so less is better. The numbers are medians of three rounds
on Windows and two on a Mac, each on a machine of its own.

### On Windows, their benchmarks

From [this pipeline run](https://github.com/D0n9X1n/SonicTerm/actions/runs/52350470296), jobs `Upstream windows 0` to `2`.

| | SonicTerm 1.6.7 | Windows Terminal 1.25 | Rio 0.6.0 |
| --- | ---: | ---: | ---: |
| ASCII characters | 🟢 **150** | 88.5 | 115 |
| Unicode text | 🟢 **162** | 104 | 123 |
| Letters with accents | 112 | 🟢 **123** | 55.7 |
| Control codes | 🟢 **58** | 32.1 | 31.7 |
| Long control codes | 🟢 **109** | 50.5 | 87.8 |
| Images | 🟢 **154** | 74.7 | 144 |

| | SonicTerm 1.6.7 | Windows Terminal 1.25 | Rio 0.6.0 |
| --- | ---: | ---: | ---: |
| `cursor_motion` | 🟢 **31** | 35 | 46 |
| `dense_cells` | 🟢 **33** | 40 | 51 |
| `light_cells` | 🟢 **4** | 🟢 **4** | 7 |
| `medium_cells` | 🟢 **195** | 198 | 424 |
| `scrolling` | 🟢 **36,140** | 36,840 | 84,450 |
| `scrolling_bottom_region` | 🟢 **36,500** | 37,190 | 83,090 |
| `scrolling_bottom_small_region` | 🟢 **37,080** | 37,700 | 82,000 |
| `scrolling_fullscreen` | 🟢 **606** | 620 | 1,043 |
| `scrolling_top_region` | 🟢 **37,220** | 37,540 | 83,670 |
| `scrolling_top_small_region` | 🟢 **36,930** | 37,300 | 88,580 |
| `sync_medium_cells` | 🟢 **195** | 198 | 203 |
| `unicode` | 🟢 **9** | 10 | 10 |

- **Letters with accents:** the one test Windows Terminal wins, by 10%.
- **`vtebench` on Windows:** SonicTerm and Windows Terminal are close in most of its tests, because Windows
  passes this output through its own console first.

### On a Mac, their benchmarks

From [this pipeline run](https://github.com/D0n9X1n/SonicTerm/actions/runs/52356562313), jobs `Mac 0` and `Mac 1`.

| | SonicTerm 1.6.7 | Ghostty 1.4.0 | Alacritty 0.17.0 |
| --- | ---: | ---: | ---: |
| ASCII characters | 🟢 **308** | 222 | 84.6 |
| Unicode text | 218 | 🟢 **306** | 115 |
| Letters with accents | 🟢 **98.7** | 40.5 | 46 |
| Control codes | 🟢 **97.9** | 94.3 | 51.7 |
| Long control codes | 🟢 **299** | 251 | 123 |
| Images | 🟢 **300** | 269 | 184 |

| | SonicTerm 1.6.7 | Ghostty 1.4.0 | Alacritty 0.17.0 |
| --- | ---: | ---: | ---: |
| `cursor_motion` | 16.5 | 20 | 🟢 **15.5** |
| `dense_cells` | 13.5 | 15 | 🟢 **13** |
| `light_cells` | 🟢 **7.5** | 11.5 | 11 |
| `medium_cells` | 🟢 **11.5** | 15.5 | 14.5 |
| `scrolling` | 🟢 **30.5** | 38 | 55 |
| `scrolling_bottom_region` | 32.5 | 🟢 **31.5** | 38 |
| `scrolling_bottom_small_region` | 🟢 **26** | 31 | 50.5 |
| `scrolling_fullscreen` | 🟢 **8** | 17 | 14 |
| `scrolling_top_region` | 🟢 **21.5** | 29 | 50.5 |
| `scrolling_top_small_region` | 🟢 **19** | 30 | 38.5 |
| `sync_medium_cells` | 🟢 **17** | 20.5 | 22.5 |
| `unicode` | 🟢 **10** | 11.5 | 11 |

- **Where SonicTerm is not first:** Ghostty reads Unicode text faster and is 3% ahead in
  `scrolling_bottom_region`. Alacritty is ahead by 1 ms or less in `cursor_motion` and `dense_cells`.
- **kitty itself is not in these tables.** It draws only with accelerated OpenGL, which neither hosted machine has.
- **WezTerm was not run here.** These rounds covered the terminals closest to SonicTerm in the tables above.

## What the rows mean

- **Start to program running:** from launching the app to the first line of a program in its window.
- **Query reply:** how long the terminal takes to answer a question from a program while it is
  otherwise idle. `p50` is the middle answer; 99 in a hundred are no slower than `p99`.
- **Output speed:** how fast a program can print. `plain` is short lines of text, `color` has many
  colors and styles, `unicode` mixes scripts, wide characters and accents, `wrapped` has lines
  longer than the window, and `screen` rewrites a full screen in place, as an editor does.
  `fullscreen` scrolls the whole screen of a full-screen program, and `region` a part of it. `controls` moves, erases, styles and repeats characters, `combining` puts one to
  three accents on each letter, `strings` sends messages that no terminal shows, and `images` uploads and
  deletes small images. A terminal without kitty graphics only skips those images.
- **CPU per MiB of output:** the work behind that speed, which costs battery.
- **Idle CPU:** an open window with nothing happening, right after output, so a cursor may still blink. SonicTerm's
  rests after 15 seconds. The line below the table of a comparison gives the same figure from 16 seconds on.
- **Memory:** what the app's own process holds after the whole run, and the most it ever held.

## Why it is fast

- **Text is handled in runs.** A stretch of printable text, a color change or a cursor move is
  read as one unit, and a run of characters is written into its row in one step.
- **A row knows itself.** It remembers where its text ends and whether it holds anything special,
  so scrolling a row away or erasing it does not read it again.
- **Text nobody can see is not drawn into the screen.** When a flood scrolls lines away before the window can show
  them, they go straight to the history, or nowhere when there is none.
- **History is packed.** Most rows that leave the screen shrink. Plain text takes one byte for each
  character, and colored ASCII text two, in palette or 24-bit colors and on any background. Rows with
  links, accents or color gradients take more ([Memory](Memory)). A packed row reuses the buffers of the oldest row that history gives up.
- **Output arrives in batches.** The reader gathers what is ready and hands it over at once when
  the program pauses, so a flood is cheap and an echo is not held back.
- **A question is answered where it is read.** The thread that reads a few bytes also parses them when
  nothing else is waiting, so an answer or an echo does not wait for a second thread to wake.
- **The shell starts first.** It starts while the window is still being built.
- **Drawing never waits for reading.** The window draws from snapshots, so a busy pane cannot hold
  up a key press.

[Terminal IO and VT](Terminal-IO-and-VT), [Memory](Memory) and
[Rendering Modes](Rendering-Modes) describe each part.

## How it was measured

- **Machines:** a GitHub-hosted Mac, macOS 15.8.3 on a virtual Apple M1 with a virtual display adapter;
  and a GitHub-hosted Windows Server 2025 machine with 4 processors and no GPU.
- **Setup:** 120×32 cells, Menlo 13 with the font's own line height on the Mac and Consolas at 14 pixels
  on Windows, 8,000 history rows, and each terminal's defaults otherwise.
- **Work for these tables:** 300 questions, 4 seconds of idling (20 on Windows) and
  eleven kinds of output, five of 16 MiB and six of 8 MiB. Each was sent three times in a row, and the median
  counts. Every terminal got the same bytes.
- **Runs for these tables:** five rounds in one session on each machine. Every terminal ran once in each round, and the
  order rotated. SonicTerm is the version the tables name and the others are their official builds. A run
  counts only if no resize reached the program and every question was answered; all of them did.
- **Drawing on the Mac:** WezTerm drew through Metal instead of its default, OpenGL. A hosted Mac has no
  accelerated OpenGL, and kitty, which draws with nothing else, was left out.
- **Drawing on Windows:** every terminal drew in software. WezTerm used WebGpu instead of its default,
  because the machine has only an old OpenGL. Alacritty as released needs a newer one and was left out.
- **CPU and memory:** the terminal's own process, without helper processes or the window server.

[Development and Release](Development-and-Release#comparing-with-other-terminals) has the commands
and the exact setup.

## What it does not show

- **A key press to the screen.** Our benchmark and kitty's wait for the terminal to answer. Alacritty's measures
  how long writing and flushing a sample takes. None measures when the result appears on the screen.
- **Other computers.** The order can differ on another machine, most of all on one with a real GPU.
  Linux is not covered here.
- **Equal history.** Each terminal was asked for 8,000 rows. Ghostty counts bytes, so it can keep more.
- **A difference you will notice every day.** Few programs print faster than any of these terminals
  can read.
