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

🟢 marks the best median in a row. The range of the rounds in which every terminal finished is in brackets. Compare numbers within one
table only, because the machines differ.

Both tables come from the release's own five rounds, with the packages it published. On the Mac one SonicTerm
round did not count, so that table shows the other four. [What the rows mean](#what-the-rows-mean) describes
each row.

### On Windows, without a GPU

From [this pipeline run](https://github.com/D0n9X1n/SonicTerm/actions/runs/52397064324), job `Compare the Windows package`.

| | SonicTerm 1.6.7 | Windows Terminal 1.25 | WezTerm 20240203 | Rio 0.6.0 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **181** (180–335) | 362 (353–410) | 316 (288–327) | 313 (306–749) |
| Idle query reply, p50 (ms) | 0.209 (0.207–0.211) | 0.212 (0.21–0.217) | 🟢 **0.204** (0.195–0.211) | 0.311 (0.297–0.318) |
| Idle query reply, p99 (ms) | 🟢 **0.359** (0.322–0.402) | 0.403 (0.309–0.531) | 0.531 (0.491–13.4) | 13 (12.8–15) |
| Output speed, plain (MiB/s) | 🟢 **123** (120–131) | 112 (103–113) | 3.24 (1.88–3.33) | 60.3 (35.3–65.9) |
| Output speed, color (MiB/s) | 🟢 **50.9** (49.9–55.2) | 38.5 (37.2–40.3) | 4.27 (4.22–4.38) | 27.2 (24.9–27.6) |
| Output speed, unicode (MiB/s) | 🟢 **105** (101–109) | 101 (98.3–109) | 3.61 (3.57–3.78) | 60.3 (48.2–111) |
| Output speed, wrapped (MiB/s) | 195 (192–199) | 🟢 **204** (185–209) | 5.74 (4.98–5.89) | 117 (110–213) |
| Output speed, screen (MiB/s) | 🟢 **106** (105–111) | 86 (83.7–89.6) | 14.3 (12.8–14.4) | 59.8 (53.2–112) |
| Output speed, fullscreen (MiB/s) | 🟢 **134** (131–137) | 116 (114–121) | 3.7 (2.28–3.91) | 65 (51.2–129) |
| Output speed, region (MiB/s) | 🟢 **37.4** (36.4–37.9) | 28.1 (28–29.4) | 4.07 (4–4.13) | 18.3 (11.2–19.5) |
| Output speed, controls (MiB/s) | 🟢 **31.7** (30.9–32.6) | 23.4 (23.2–25.6) | 5.77 (5.66–5.88) | 13.9 (8–17.5) |
| Output speed, combining (MiB/s) | 37.5 (37.2–38) | 🟢 **91.9** (87.2–96.8) | 7.22 (7.06–7.44) | 26.8 (18.4–28.4) |
| Output speed, strings (MiB/s) | 🟢 **71.9** (70.1–74.1) | 57.5 (56.7–59.8) | 42.2 (41.3–45.7) | 46.5 (31.8–49.9) |
| Output speed, images (MiB/s) | 🟢 **104** (103–105) | 79.9 (76.7–81.2) | 50.4 (48.4–55.9) | 87.6 (68.2–95.9) |
| CPU per MiB of output (ms) | 🟢 **10.5** (10.2–12.4) | 23.2 (22.6–23.6) | 465 (456–486) | 63.2 (49.4–64.1) |
| Idle CPU (%) | 🟢 **0** (0–0.0781) | 4.22 (3.91–4.38) | 6.17 (5.62–6.56) | 0.781 (0.156–1.09) |
| Memory after the run (MiB) | 27.6 (25–29.4) | 🟢 **25.9** (25.9–31.5) | 536 (460–541) | 384 (381–405) |
| Lifetime peak memory (MiB) | 🟢 **32.1** (30.3–33.9) | 35.1 (34.8–36.4) | 537 (468–542) | 447 (445–447) |

**SonicTerm is best in 14 of the 18 rows.** It starts a program first, prints fastest in nine of the eleven
cases, uses the least CPU both while printing and while idle, and has the lowest peak memory.

- **Letters with accents:** Windows Terminal reads `combining` two and a half times as fast.
- **Wrapped lines:** second. Windows Terminal is ahead by 4%.
- **Answers:** SonicTerm is first at p99. WezTerm is ahead by 0.005 ms at p50.
- **Memory after the run:** second. Windows Terminal holds 2 MiB less.
- **Close rows:** Unicode output is close to Windows Terminal: the ranges overlap and the medians differ by 3%.
  Peak memory is close too, but SonicTerm used less in every round.
- **WezTerm and Rio:** here the processor stands in for the missing GPU, which is a likely reason for their
  low output speed. These numbers do not show how they do on a computer with a GPU.

### On a Mac

From [this pipeline run](https://github.com/D0n9X1n/SonicTerm/actions/runs/52397064324), job `Compare the macOS package`.

| | SonicTerm 1.6.7 | Ghostty 1.4.0 | Alacritty 0.17.0 | WezTerm 20240203 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **306** (256–437) | 513 (303–700) | 456 (390–640) | 469 (265–626) |
| Idle query reply, p50 (ms) | 🟢 **0.163** (0.117–0.199) | 0.214 (0.137–0.228) | 0.261 (0.244–0.331) | 23.4 (23.1–23.6) |
| Idle query reply, p99 (ms) | 🟢 **0.647** (0.393–0.857) | 1.21 (0.865–1.49) | 1.76 (1.11–2.4) | 33.1 (32.8–33.7) |
| Output speed, plain (MiB/s) | 🟢 **84.4** (80.7–134) | 63.9 (58.9–82) | 50.6 (43.6–57.5) | 23.2 (22.2–24) |
| Output speed, color (MiB/s) | 🟢 **80.8** (66.7–98.3) | 66.7 (62–76.6) | 71 (43.9–86.8) | 32 (29–36.4) |
| Output speed, unicode (MiB/s) | 🟢 **91.6** (83.3–96.3) | 78.7 (60.2–108) | 71.7 (65–84.2) | 20.7 (17.1–24.1) |
| Output speed, wrapped (MiB/s) | 🟢 **114** (55–142) | 81.2 (74.9–115) | 69.8 (51.7–82.2) | 21.9 (18.4–27.1) |
| Output speed, screen (MiB/s) | 🟢 **93** (74.3–138) | 84.6 (72.1–95.7) | 66.4 (63–77.5) | 13.7 (12.1–14.1) |
| Output speed, fullscreen (MiB/s) | 🟢 **89.1** (79.6–134) | 77.1 (64–99.1) | 67.1 (61.2–81.5) | 22 (21.5–23) |
| Output speed, region (MiB/s) | 🟢 **92.4** (79.2–141) | 88.3 (69.2–109) | 76.3 (51.9–80.9) | 22.1 (18.5–22.9) |
| Output speed, controls (MiB/s) | 66.5 (53.3–116) | 🟢 **66.8** (51.4–72.7) | 48.2 (45.9–52.8) | 10.5 (9.55–10.7) |
| Output speed, combining (MiB/s) | 🟢 **58.2** (50.8–71.8) | 13.4 (12.7–15.2) | 25.5 (24.5–34.6) | 27.5 (22.7–28.7) |
| Output speed, strings (MiB/s) | 88.5 (84.8–145) | 🟢 **104** (79.2–142) | 27.8 (21.5–32.6) | 61.4 (57.3–63.5) |
| Output speed, images (MiB/s) | 🟢 **90.4** (82.1–149) | 76.1 (68.3–117) | 52.1 (45.1–65.1) | 52.5 (49.9–63.3) |
| CPU per MiB of output (ms) | 🟢 **19.1** (15.1–21.3) | 31.7 (28–32.6) | 28.1 (26.4–29.2) | 64 (60–67.7) |
| Idle CPU (%) | 0.86 (0.419–1.11) | 🟢 **0.354** (0.185–0.426) | 0.515 (0.441–0.71) | 1.46 (1.16–1.75) |
| Memory after the run (MiB) | 46.2 (45.4–50.5) | 🟢 **45.2** (44.2–46.1) | 54.8 (54.5–55) | 73 (71.8–74.1) |
| Lifetime peak memory (MiB) | 🟢 **50.1** (48.3–55) | 109 (64.3–112) | 89.1 (89–89.3) | 88.9 (84.3–95.3) |

**SonicTerm is best in 14 of the 18 rows.** It starts a program first, prints fastest in nine of the eleven
cases, uses the least CPU for them, gives the quickest answers, and has the lowest peak memory.

- **Ranges:** a hosted Mac is a small, shared virtual machine, so runs differ a lot and most ranges
  overlap. A close row, such as `controls` or `region`, can turn out the other way in a single run.
- **Long control strings:** second. Ghostty is ahead by 18% in `strings`, and by less than 1% in `controls`.
- **Idle CPU:** behind Ghostty and Alacritty, and ahead of WezTerm.
- **Memory after the run:** second. Ghostty holds 2% less.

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
  counts only if no resize reached the program and every question was answered; all but one did.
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
