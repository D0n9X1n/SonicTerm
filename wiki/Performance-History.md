# Performance

[简体中文](Performance-History-zh-CN)

**SonicTerm is the terminal to beat.** It leads every terminal we measured on a Mac and on Windows, in our own
benchmark and in the ones that kitty and Alacritty wrote. You can run all three yourself:

| Benchmark | Script | Who wrote it | SonicTerm on a Mac | SonicTerm on Windows |
| --- | --- | --- | --- | --- |
| [Ours](#results) | [`scripts/terminal-compare.py`](https://github.com/D0n9X1n/SonicTerm/blob/main/scripts/terminal-compare.py) | SonicTerm | best in 14 of 18 | best in 14 of 18 |
| [kitty's](#in-kittys-and-alacrittys-own-benchmarks) | [`kitten __benchmark__`](https://sw.kovidgoyal.net/kitty/performance/) | kitty | best in 5 of 6 | best in 5 of 6 |
| [Alacritty's](#in-kittys-and-alacrittys-own-benchmarks) | [`vtebench`](https://github.com/alacritty/vtebench) | Alacritty | best in 9 of 12 | best in 12 of 12, one shared |

[`scripts/upstream-bench.py`](https://github.com/D0n9X1n/SonicTerm/blob/main/scripts/upstream-bench.py) starts kitty's and Alacritty's benchmarks and changes
neither. Everything ran on GitHub-hosted machines. On each of them every terminal ran the same cases with the
same grid and the same font. Our own benchmark also sends every terminal the same bytes.

## Results

These are the numbers of our own script, `scripts/terminal-compare.py`.

🟢 marks the best median in a row. The range of all runs is in brackets. Compare numbers within one
table only, because the machines differ.

Both tables come from five rounds with a build made right before the release. [What the rows
mean](#what-the-rows-mean) describes each row.

### On Windows, without a GPU

From [this pipeline run](https://github.com/D0n9X1n/SonicTerm/actions/runs/52350470296), job `Compare windows`.

| | SonicTerm 1.6.7 | Windows Terminal 1.25 | WezTerm 20240203 | Rio 0.6.0 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **196** (180–316) | 367 (357–438) | 313 (293–338) | 338 (314–689) |
| Idle query reply, p50 (ms) | 0.223 (0.205–0.247) | 0.208 (0.204–0.236) | 🟢 **0.196** (0.188–0.201) | 0.347 (0.284–0.396) |
| Idle query reply, p99 (ms) | 0.503 (0.415–0.612) | 🟢 **0.411** (0.297–0.944) | 0.5 (0.425–0.871) | 13.1 (12.8–13.4) |
| Output speed, plain (MiB/s) | 🟢 **123** (122–128) | 109 (94.3–112) | 3.24 (1.95–3.29) | 58.8 (49.8–70.8) |
| Output speed, color (MiB/s) | 🟢 **49.5** (49.1–55.5) | 38.4 (36.9–39.8) | 4.27 (4.15–4.35) | 24.8 (16–28) |
| Output speed, unicode (MiB/s) | 🟢 **105** (84.8–110) | 103 (95.8–109) | 3.75 (3.61–3.83) | 54.5 (43.6–109) |
| Output speed, wrapped (MiB/s) | 🟢 **202** (185–206) | 195 (177–207) | 5.74 (5.48–5.95) | 118 (77.7–211) |
| Output speed, screen (MiB/s) | 🟢 **109** (108–111) | 83.3 (80–86.8) | 14.2 (13.9–14.2) | 53.1 (35.5–109) |
| Output speed, fullscreen (MiB/s) | 🟢 **135** (134–140) | 113 (110–116) | 3.83 (3.57–3.91) | 62.3 (52.4–130) |
| Output speed, region (MiB/s) | 🟢 **37.8** (37–38.4) | 28.1 (25.8–28.3) | 4.11 (4.02–4.14) | 18.9 (12.6–19.9) |
| Output speed, controls (MiB/s) | 🟢 **31.6** (20–32.6) | 24 (23.6–24.9) | 5.85 (5.66–5.88) | 13.5 (11.3–17) |
| Output speed, combining (MiB/s) | 36.8 (32.2–37.9) | 🟢 **92.7** (82.2–94.4) | 7.14 (5.27–7.33) | 27.4 (18.6–29.2) |
| Output speed, strings (MiB/s) | 🟢 **72** (65.8–75.3) | 56.6 (36.5–58.9) | 40.7 (37.1–41.9) | 46.6 (33.7–49.7) |
| Output speed, images (MiB/s) | 🟢 **105** (83.8–109) | 78.3 (68.6–80.8) | 52.9 (41.5–58.6) | 90.9 (79.9–95.6) |
| CPU per MiB of output (ms) | 🟢 **11.8** (11.3–12.1) | 23.9 (23.4–24.1) | 463 (449–488) | 67.6 (46–74.4) |
| Idle CPU (%) | 🟢 **0.0781** (0–0.0781) | 4.14 (3.91–4.45) | 6.09 (5.16–6.64) | 0.781 (0.469–1.17) |
| Memory after the run (MiB) | 28.6 (26.7–29.8) | 🟢 **25.9** (25.8–31.4) | 524 (466–533) | 400 (382–409) |
| Lifetime peak memory (MiB) | 🟢 **33.2** (29.9–34.1) | 35 (34.7–36.5) | 533 (470–536) | 447 (445–450) |

**SonicTerm is best in 14 of the 18 rows.** It starts a program first, prints fastest in ten of the eleven
cases, uses the least CPU both while printing and while idle, and has the lowest peak memory.

- **Letters with accents:** Windows Terminal reads `combining` two and a half times as fast.
- **Answers:** WezTerm is ahead by 0.03 ms at p50, and Windows Terminal by 0.09 ms at p99.
- **Memory after the run:** second. Windows Terminal holds 3 MiB less.
- **Close rows:** Unicode and wrapped output are close to Windows Terminal: the ranges overlap and the medians
  differ by 2% to 4%. Peak memory is close too, but SonicTerm used less in every round.
- **WezTerm and Rio:** here the processor stands in for the missing GPU, which is a likely reason for their
  low output speed. These numbers do not show how they do on a computer with a GPU.

### On a Mac

From [this pipeline run](https://github.com/D0n9X1n/SonicTerm/actions/runs/52356562313), job `Mac 0`.

| | SonicTerm 1.6.7 | Ghostty 1.4.0 | Alacritty 0.17.0 | WezTerm 20240203 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **343** (238–1,460) | 479 (412–977) | 479 (277–680) | 346 (299–470) |
| Idle query reply, p50 (ms) | 🟢 **0.169** (0.144–0.221) | 0.214 (0.164–0.251) | 0.319 (0.248–0.336) | 22.8 (22.2–23.7) |
| Idle query reply, p99 (ms) | 🟢 **0.521** (0.495–0.64) | 0.647 (0.512–1.35) | 1.39 (0.67–1.6) | 32.3 (31.1–33.3) |
| Output speed, plain (MiB/s) | 🟢 **84.6** (30.5–95.1) | 66.5 (64.9–75.1) | 51 (45–54) | 22.3 (19.8–26.6) |
| Output speed, color (MiB/s) | 🟢 **79.7** (78.2–115) | 65.6 (63.9–72.3) | 47.6 (44.1–70.1) | 31 (30.1–37.1) |
| Output speed, unicode (MiB/s) | 🟢 **89.3** (77.2–108) | 67.5 (63.6–96.4) | 48.8 (35–61.9) | 24.2 (22.7–25.9) |
| Output speed, wrapped (MiB/s) | 81.1 (57–131) | 🟢 **82.5** (77–94.1) | 46.5 (39.2–56.8) | 23.6 (22.7–24.7) |
| Output speed, screen (MiB/s) | 85.4 (78.9–103) | 🟢 **92** (59.6–99.5) | 55.5 (44.4–74.3) | 14 (13.2–15.8) |
| Output speed, fullscreen (MiB/s) | 🟢 **81.9** (73.8–137) | 72.2 (56.4–97.2) | 55 (43.2–59) | 22.1 (18.3–24.5) |
| Output speed, region (MiB/s) | 🟢 **82.2** (79.3–145) | 65.5 (58.2–101) | 47.6 (43.9–66.2) | 20.7 (17.9–24.7) |
| Output speed, controls (MiB/s) | 🟢 **76.2** (67.4–89.7) | 64.7 (58.3–84.1) | 48.1 (39.1–59) | 10.7 (9.06–12.9) |
| Output speed, combining (MiB/s) | 🟢 **51.1** (42.6–57.3) | 13.9 (12.9–14.4) | 23.7 (19.3–28.9) | 26.8 (23.5–31.3) |
| Output speed, strings (MiB/s) | 🟢 **94** (83.3–113) | 82.8 (75.9–114) | 22.2 (21–30.2) | 66.6 (54.5–75.9) |
| Output speed, images (MiB/s) | 🟢 **92.3** (90–124) | 75.1 (71–127) | 41.9 (39–60) | 54.1 (49.5–56.1) |
| CPU per MiB of output (ms) | 🟢 **21** (16.4–21.5) | 31.1 (29.9–32.6) | 33.4 (30.6–38.6) | 62.4 (51.4–65.1) |
| Idle CPU (%) | 0.857 (0.629–1.06) | 🟢 **0.42** (0.303–0.465) | 0.605 (0.215–1.01) | 1.06 (0.782–1.51) |
| Memory after the run (MiB) | 47.4 (45.2–48.9) | 🟢 **46** (43.9–57.3) | 54.8 (54.7–55.1) | 71.3 (69.7–76.6) |
| Lifetime peak memory (MiB) | 🟢 **50.8** (47.9–53.5) | 109 (64.4–111) | 89.2 (89–89.3) | 88.6 (85.4–92.5) |

**SonicTerm is best in 14 of the 18 rows.** It starts a program first, prints fastest in nine of the eleven
cases, uses the least CPU for them, gives the quickest answers, and has the lowest peak memory.

- **Ranges:** a hosted Mac is a small, shared virtual machine, so runs differ a lot and most ranges
  overlap. A close row, such as wrapped output or the start, can turn out the other way in a single run.
- **Wrapped lines and screen updates:** second. Ghostty is ahead by 2% in `wrapped` and 8% in `screen`.
- **Idle CPU:** behind Ghostty and Alacritty, and ahead of WezTerm.
- **Memory after the run:** second. Ghostty holds 3% less.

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
- **Idle CPU:** an open window with nothing happening.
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
  order rotated. SonicTerm is a build made right before the release and the others are their official builds. A run
  counts only if the grid never changed and every question was answered; all did.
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
