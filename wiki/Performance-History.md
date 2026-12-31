# Performance

[简体中文](Performance-History-zh-CN)

**SonicTerm is the terminal to beat.** It leads every terminal we measured on a Mac and on Windows, in our own
benchmark and in the ones that kitty and Alacritty wrote. You can run all three yourself:

| Benchmark | Script | Who wrote it | SonicTerm on a Mac | SonicTerm on Windows |
| --- | --- | --- | --- | --- |
| [Ours](#results) | [`scripts/terminal-compare.py`](https://github.com/D0n9X1n/SonicTerm/blob/main/scripts/terminal-compare.py) | SonicTerm | best in 15 of 18 | best in 14 of 18 |
| [kitty's](#in-kittys-and-alacrittys-own-benchmarks) | [`kitten __benchmark__`](https://sw.kovidgoyal.net/kitty/performance/) | kitty | best in 5 of 6 | best in 5 of 6 |
| [Alacritty's](#in-kittys-and-alacrittys-own-benchmarks) | [`vtebench`](https://github.com/alacritty/vtebench) | Alacritty | best in 9 of 12 | best in 12 of 12, one shared |

[`scripts/upstream-bench.py`](https://github.com/D0n9X1n/SonicTerm/blob/main/scripts/upstream-bench.py) starts kitty's and Alacritty's benchmarks and changes
neither. Everything ran on GitHub-hosted machines. On each of them every terminal ran the same cases with the
same grid and the same font. Our own benchmark also sends every terminal the same bytes.

## Results

These are the numbers of our own script, `scripts/terminal-compare.py`.

🟢 marks the best median in a row. The range of the rounds in which every terminal finished is in brackets. Compare numbers within one
table only, because the machines differ.

Both tables come from the release's own five rounds, with the packages it published. Every round counted.
[What the rows mean](#what-the-rows-mean) describes each row.

### On Windows, without a GPU

From [this pipeline run](https://github.com/D0n9X1n/SonicTerm/actions/runs/52916828735), job `Compare the Windows package`.

| | SonicTerm 1.6.9 | Windows Terminal 1.25 | WezTerm 20240203 | Rio 0.6.0 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **180** (178–344) | 365 (354–392) | 309 (297–370) | 319 (315–729) |
| Idle query reply, p50 (ms) | 0.207 (0.205–0.21) | 0.207 (0.206–0.211) | 🟢 **0.203** (0.195–0.219) | 0.304 (0.284–0.316) |
| Idle query reply, p99 (ms) | 🟢 **0.332** (0.312–0.377) | 0.39 (0.33–0.422) | 0.523 (0.396–7.37) | 12.9 (12.6–13.3) |
| Output speed, plain (MiB/s) | 🟢 **121** (94–132) | 104 (86–113) | 3.24 (3.2–3.29) | 59.4 (58.3–63.7) |
| Output speed, color (MiB/s) | 🟢 **49.4** (39.9–53.6) | 37.2 (32.7–39.8) | 4.17 (4.15–4.25) | 26.5 (26.5–28.4) |
| Output speed, unicode (MiB/s) | 🟢 **103** (73.8–106) | 99.7 (92.9–110) | 3.71 (3.6–3.88) | 52.6 (44.3–107) |
| Output speed, wrapped (MiB/s) | 191 (64.2–204) | 🟢 **197** (178–203) | 5.73 (5.49–5.86) | 121 (116–213) |
| Output speed, screen (MiB/s) | 🟢 **103** (78.8–105) | 84.2 (82.2–86.2) | 13.9 (13.6–14.3) | 53.6 (50.1–111) |
| Output speed, fullscreen (MiB/s) | 🟢 **128** (103–137) | 113 (107–122) | 3.83 (3.61–3.85) | 63.8 (59.1–125) |
| Output speed, region (MiB/s) | 🟢 **36.3** (25.9–37.2) | 27.6 (23.9–28.7) | 4.01 (3.98–4.07) | 19.6 (16.9–22.1) |
| Output speed, controls (MiB/s) | 🟢 **31.3** (23.8–31.9) | 23.3 (17.9–24.6) | 5.56 (4.82–5.73) | 14.9 (13.3–15.8) |
| Output speed, combining (MiB/s) | 70.6 (46.9–74.1) | 🟢 **86** (71.5–92.7) | 6.99 (6.93–7.03) | 27.6 (26.2–28.7) |
| Output speed, strings (MiB/s) | 🟢 **68.2** (60.7–70.1) | 57 (43.8–58.1) | 41.5 (38.6–45.2) | 48.1 (45.8–49.1) |
| Output speed, images (MiB/s) | 🟢 **101** (86.1–105) | 77.7 (63.1–79.6) | 52.9 (50.2–56.3) | 95.4 (84.9–96.4) |
| CPU per MiB of output (ms) | 🟢 **10.7** (9.68–12.8) | 23.7 (22.6–28.2) | 458 (454–474) | 62.9 (46.8–65.5) |
| Idle CPU (%) | 🟢 **0** (0–0.156) | 4.22 (3.98–4.37) | 5.94 (5.23–6.64) | 0.781 (0.703–1.02) |
| Memory after the run (MiB) | 29.2 (24.7–32.6) | 🟢 **25.9** (25.7–31.2) | 531 (459–541) | 385 (378–400) |
| Lifetime peak memory (MiB) | 🟢 **31.7** (29.2–33.9) | 35 (34.8–36.4) | 535 (469–542) | 447 (444–449) |

**SonicTerm is best in 14 of the 18 rows.** It starts a program first, prints fastest in nine of the eleven
cases, uses the least CPU both while printing and while idle, and has the lowest peak memory.

- **Letters with accents:** second. Windows Terminal reads `combining` 22% faster.
- **Wrapped lines:** second. Windows Terminal is ahead by 3%, and the ranges overlap.
- **Answers:** SonicTerm is first at p99. At p50 it is level with Windows Terminal, and WezTerm is
  ahead by 0.004 ms. The ranges overlap.
- **Memory after the run:** second. Windows Terminal holds 3.3 MiB less.
- **Close rows:** `unicode` is close to Windows Terminal: the ranges overlap and the medians differ by 3%.
- **WezTerm and Rio:** here the processor stands in for the missing GPU, which is a likely reason for their
  low output speed. These numbers do not show how they do on a computer with a GPU.

### On a Mac

From [this pipeline run](https://github.com/D0n9X1n/SonicTerm/actions/runs/52916828735), job `Compare the macOS package`.

| | SonicTerm 1.6.9 | Ghostty 1.4.0 | Alacritty 0.17.0 | WezTerm 20240203 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **468** (316–996) | 836 (622–995) | 496 (319–676) | 495 (357–997) |
| Idle query reply, p50 (ms) | 🟢 **0.153** (0.14–0.163) | 0.172 (0.142–0.218) | 0.238 (0.225–0.246) | 22.2 (12.9–23.4) |
| Idle query reply, p99 (ms) | 🟢 **0.434** (0.404–0.563) | 0.506 (0.366–1.09) | 1.9 (1.51–2.59) | 32 (28.1–32.8) |
| Output speed, plain (MiB/s) | 🟢 **89.9** (58.1–135) | 74.4 (60.8–93) | 38 (29.2–43.4) | 19.4 (16.1–24.1) |
| Output speed, color (MiB/s) | 🟢 **85.6** (81.1–114) | 59.5 (48.1–91.5) | 42.9 (41.9–51.4) | 27.5 (23.3–30) |
| Output speed, unicode (MiB/s) | 67.7 (54.9–90.9) | 🟢 **69.8** (53.4–94.3) | 41.5 (39.6–44.6) | 20.2 (19–25.1) |
| Output speed, wrapped (MiB/s) | 🟢 **85.2** (69.7–119) | 74.3 (57.2–103) | 46 (39.7–46.7) | 19.4 (15.6–24.5) |
| Output speed, screen (MiB/s) | 🟢 **85.5** (74.5–86.7) | 68.2 (59.2–102) | 42.1 (39.8–44.9) | 12.9 (10–13.7) |
| Output speed, fullscreen (MiB/s) | 🟢 **86.5** (85.4–130) | 64.5 (61.2–96.3) | 43.8 (40.9–45.5) | 19.8 (17.8–23.1) |
| Output speed, region (MiB/s) | 🟢 **85.4** (79.6–110) | 64.1 (55.2–97.4) | 41.1 (31.8–54.6) | 18.4 (16.9–22.4) |
| Output speed, controls (MiB/s) | 🟢 **81.7** (76–110) | 53.2 (49.7–80.8) | 45.2 (30.3–48.3) | 10 (6.94–11.3) |
| Output speed, combining (MiB/s) | 🟢 **79.2** (36.4–110) | 12.9 (10.8–13.4) | 20 (16.5–23.6) | 26 (20.5–30.3) |
| Output speed, strings (MiB/s) | 🟢 **105** (89.4–120) | 73.6 (69.1–140) | 22.1 (19.8–26.2) | 64.2 (43–74.5) |
| Output speed, images (MiB/s) | 🟢 **96.8** (82.4–128) | 70.9 (63.2–129) | 47.7 (42–63.4) | 52.2 (45–60.6) |
| CPU per MiB of output (ms) | 🟢 **18.7** (15–22.4) | 35.5 (25.6–41.7) | 40.3 (37.5–42.7) | 63.8 (60.8–76.4) |
| Idle CPU (%) | 0.678 (0.154–0.912) | 🟢 **0.283** (0.272–0.347) | 0.622 (0.0145–0.928) | 1.15 (0.953–1.31) |
| Memory after the run (MiB) | 47.4 (44.3–50.1) | 🟢 **45.5** (43.3–57.2) | 55.1 (55–55.5) | 70.4 (69.5–75.9) |
| Lifetime peak memory (MiB) | 🟢 **50.6** (47.8–53.7) | 110 (62.8–111) | 89.5 (89.4–89.9) | 86.7 (82.6–94) |

**SonicTerm is best in 15 of the 18 rows.** It starts a program first, prints fastest in ten of the eleven
cases, uses the least CPU for them, gives the quickest answers, and has the lowest peak memory.

- **Ranges:** a hosted Mac is a small, shared virtual machine, so runs differ a lot and most ranges
  overlap. A close row, such as `unicode`, can turn out the other way in a single run.
- **Unicode text:** second. Ghostty is ahead by 3%, and the ranges overlap.
- **Letters with accents:** SonicTerm reads `combining` three times as fast as WezTerm, the next one.
- **Idle CPU:** behind Ghostty and, by a little, Alacritty, and ahead of WezTerm. Once its cursor rests, SonicTerm uses less
  than any of them: less than 0.01% at the median.
- **Memory after the run:** second. Ghostty holds 4% less.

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
