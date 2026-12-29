# Performance

[简体中文](Performance-History-zh-CN)

**SonicTerm is the terminal to beat.** It leads every terminal we measured on a Mac and on Windows, in our own
benchmark and in the ones that kitty and Alacritty wrote. You can run all three yourself:

| Benchmark | Script | Who wrote it | SonicTerm on a Mac | SonicTerm on Windows |
| --- | --- | --- | --- | --- |
| [Ours](#results) | [`scripts/terminal-compare.py`](https://github.com/D0n9X1n/SonicTerm/blob/main/scripts/terminal-compare.py) | SonicTerm | best in 16 of 18 | best in 14 of 18 |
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

From [this pipeline run](https://github.com/D0n9X1n/SonicTerm/actions/runs/52542453745), job `Compare the Windows package`.

| | SonicTerm 1.6.8 | Windows Terminal 1.25 | WezTerm 20240203 | Rio 0.6.0 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **192** (186–338) | 382 (336–426) | 305 (298–339) | 314 (307–773) |
| Idle query reply, p50 (ms) | 0.233 (0.207–0.263) | 0.207 (0.204–0.286) | 🟢 **0.199** (0.195–0.213) | 0.323 (0.291–0.397) |
| Idle query reply, p99 (ms) | 🟢 **0.355** (0.303–0.428) | 0.421 (0.304–0.574) | 0.492 (0.391–0.706) | 12.9 (12.9–15.5) |
| Output speed, plain (MiB/s) | 🟢 **122** (119–131) | 107 (81.9–112) | 3.25 (3.15–3.31) | 61.9 (50.8–63.6) |
| Output speed, color (MiB/s) | 🟢 **49.5** (48.2–56.2) | 38.4 (27.7–41.7) | 4.27 (4.22–4.41) | 26.7 (24.5–28.9) |
| Output speed, unicode (MiB/s) | 94.8 (80.4–106) | 🟢 **101** (75.5–104) | 3.71 (3.64–3.75) | 54.8 (46–106) |
| Output speed, wrapped (MiB/s) | 🟢 **196** (185–202) | 190 (157–203) | 5.59 (5.53–5.86) | 115 (109–215) |
| Output speed, screen (MiB/s) | 🟢 **106** (103–110) | 83.9 (59.3–87) | 14.2 (13.5–14.3) | 55 (48.8–109) |
| Output speed, fullscreen (MiB/s) | 🟢 **135** (131–136) | 111 (94.3–118) | 3.81 (3.66–3.95) | 69.2 (60.4–130) |
| Output speed, region (MiB/s) | 🟢 **37.1** (36.3–37.7) | 28 (20.6–28.2) | 4.06 (3.98–4.13) | 18.2 (17.6–18.8) |
| Output speed, controls (MiB/s) | 🟢 **31.9** (28.7–32.4) | 23.8 (17–24.9) | 5.7 (5.66–5.8) | 13.9 (13.3–15.7) |
| Output speed, combining (MiB/s) | 68 (64.5–70) | 🟢 **90.1** (69.6–94.6) | 6.87 (6.54–7.54) | 27.2 (26.6–28) |
| Output speed, strings (MiB/s) | 🟢 **70.7** (69.6–72.9) | 57.1 (43.7–58.2) | 42.3 (38.9–46.9) | 48.4 (44.6–49.3) |
| Output speed, images (MiB/s) | 🟢 **104** (102–106) | 76.9 (58.4–80.4) | 55.2 (53.6–59.7) | 95.7 (84.2–97.8) |
| CPU per MiB of output (ms) | 🟢 **11.2** (10.4–11.3) | 23.7 (23.4–29.6) | 465 (454–470) | 62.5 (49.4–69.5) |
| Idle CPU (%) | 🟢 **0** (0–0) | 4.22 (3.67–4.61) | 5.93 (5.16–6.09) | 0.781 (0.469–0.859) |
| Memory after the run (MiB) | 30 (24.4–31.1) | 🟢 **25.9** (25.8–31.3) | 531 (474–542) | 403 (379–410) |
| Lifetime peak memory (MiB) | 🟢 **31.5** (31.4–33.8) | 35 (34.8–36.7) | 534 (475–546) | 447 (445–449) |

**SonicTerm is best in 14 of the 18 rows.** It starts a program first, prints fastest in nine of the eleven
cases, uses the least CPU both while printing and while idle, and has the lowest peak memory.

- **Letters with accents:** second. Windows Terminal reads `combining` 33% faster. SonicTerm is 81%
  faster here than its previous release was in the same rounds.
- **Unicode text:** second. Windows Terminal is ahead by 7%.
- **Answers:** SonicTerm is first at p99. At p50 it is third, behind WezTerm and Windows Terminal.
  The ranges overlap, and WezTerm is ahead by 0.034 ms.
- **Memory after the run:** second. Windows Terminal holds 4.1 MiB less.
- **Close rows:** `wrapped` is close to Windows Terminal: the ranges overlap and the medians differ by 3%.
- **WezTerm and Rio:** here the processor stands in for the missing GPU, which is a likely reason for their
  low output speed. These numbers do not show how they do on a computer with a GPU.

### On a Mac

From [this pipeline run](https://github.com/D0n9X1n/SonicTerm/actions/runs/52542453745), job `Compare the macOS package`.

| | SonicTerm 1.6.8 | Ghostty 1.4.0 | Alacritty 0.17.0 | WezTerm 20240203 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **370** (219–686) | 576 (416–1110) | 426 (241–828) | 445 (316–654) |
| Idle query reply, p50 (ms) | 🟢 **0.154** (0.0869–0.221) | 0.237 (0.131–0.251) | 0.258 (0.17–0.344) | 23.9 (13.3–24.3) |
| Idle query reply, p99 (ms) | 🟢 **0.605** (0.354–0.691) | 0.874 (0.575–1.82) | 1.65 (1.29–2.39) | 32.3 (17.9–32.7) |
| Output speed, plain (MiB/s) | 🟢 **117** (78.6–145) | 93.3 (70.5–128) | 53.6 (35.3–81.6) | 22.7 (19.1–24) |
| Output speed, color (MiB/s) | 🟢 **116** (83.8–141) | 110 (70–115) | 60 (37.5–98.2) | 32.5 (28–33.4) |
| Output speed, unicode (MiB/s) | 🟢 **97.5** (63.4–130) | 87.8 (58.8–126) | 55.3 (37.6–69.9) | 24.2 (18.9–26.2) |
| Output speed, wrapped (MiB/s) | 🟢 **103** (77.7–140) | 102 (68.7–127) | 67.1 (44.2–81.9) | 23.9 (20.1–24.8) |
| Output speed, screen (MiB/s) | 🟢 **109** (58.5–125) | 90.9 (62.3–125) | 50.9 (40.7–83) | 13.6 (11.9–14.3) |
| Output speed, fullscreen (MiB/s) | 🟢 **116** (69.6–145) | 97.9 (62.8–128) | 49.1 (46.9–95.5) | 23 (20.9–25.4) |
| Output speed, region (MiB/s) | 🟢 **139** (79.6–143) | 81.6 (33.3–123) | 47.2 (38.5–93) | 21.2 (15.9–22.9) |
| Output speed, controls (MiB/s) | 🟢 **114** (81.3–137) | 68.8 (62.7–95) | 53.9 (41.3–57.8) | 10.8 (9.33–11.8) |
| Output speed, combining (MiB/s) | 🟢 **108** (63.5–123) | 14.1 (13.6–19.3) | 29.2 (19.6–37.9) | 29.9 (27.1–32.6) |
| Output speed, strings (MiB/s) | 🟢 **153** (79–161) | 97.2 (73.8–154) | 30 (22.7–32.9) | 62.3 (51.9–74.3) |
| Output speed, images (MiB/s) | 🟢 **153** (67.2–154) | 115 (65.5–145) | 58 (44.6–78.4) | 52.5 (45–67.6) |
| CPU per MiB of output (ms) | 🟢 **14.4** (12.2–23.4) | 27 (20.4–34.6) | 29.7 (21.2–38.1) | 58.6 (57.1–72.4) |
| Idle CPU (%) | 0.762 (0.16–0.803) | 🟢 **0.374** (0.278–0.458) | 0.543 (0.00784–0.871) | 1.28 (0.928–1.67) |
| Memory after the run (MiB) | 49 (46–52.7) | 🟢 **43.9** (43.6–59.1) | 55 (54.8–55.3) | 71.6 (67.6–74.1) |
| Lifetime peak memory (MiB) | 🟢 **51.6** (49.1–56.9) | 110 (62–112) | 89.5 (89.3–89.6) | 89.8 (83–93.8) |

**SonicTerm is best in 16 of the 18 rows.** It starts a program first, prints fastest in all eleven
cases, uses the least CPU for them, gives the quickest answers, and has the lowest peak memory.

- **Ranges:** a hosted Mac is a small, shared virtual machine, so runs differ a lot and most ranges
  overlap. A close row, such as `wrapped` or `color`, can turn out the other way in a single run.
- **Letters with accents:** SonicTerm reads `combining` more than three times as fast as WezTerm, the next one.
- **Idle CPU:** behind Ghostty and Alacritty, and ahead of WezTerm. Once its cursor rests, SonicTerm uses less
  than any of them: 0% at the median.
- **Memory after the run:** second. Ghostty holds 10% less.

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
  order rotated. SonicTerm is the published release and the others are their official builds. A run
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
