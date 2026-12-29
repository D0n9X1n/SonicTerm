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

Both tables come from five rounds of a hosted trial of 1.6.8, built just before its release. Every round
counted. [What the rows mean](#what-the-rows-mean) describes each row.

### On Windows, without a GPU

From [this pipeline run](https://github.com/D0n9X1n/SonicTerm/actions/runs/52471966614), job `Trial windows`.

| | SonicTerm 1.6.8 | Windows Terminal 1.25 | WezTerm 20240203 | Rio 0.6.0 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **142** (125–250) | 267 (237–289) | 239 (190–264) | 247 (210–563) |
| Idle query reply, p50 (ms) | 0.169 (0.111–0.199) | 0.118 (0.109–0.177) | 🟢 **0.104** (0.1–0.169) | 0.25 (0.168–0.297) |
| Idle query reply, p99 (ms) | 🟢 **0.258** (0.154–0.293) | 0.259 (0.152–0.773) | 0.335 (0.31–0.438) | 7.77 (7.63–8.2) |
| Output speed, plain (MiB/s) | 🟢 **223** (214–244) | 207 (196–209) | 6.62 (6.38–6.67) | 124 (111–137) |
| Output speed, color (MiB/s) | 🟢 **93.2** (91.7–105) | 77.5 (70.2–81) | 7.12 (7.04–7.38) | 55.7 (50.5–66.8) |
| Output speed, unicode (MiB/s) | 165 (112–211) | 🟢 **191** (186–202) | 7.2 (7.1–7.65) | 105 (94.3–206) |
| Output speed, wrapped (MiB/s) | 🟢 **376** (338–402) | 370 (354–407) | 8.61 (7.96–9.08) | 241 (224–401) |
| Output speed, screen (MiB/s) | 🟢 **204** (195–206) | 173 (163–184) | 29 (28.7–29.6) | 127 (119–206) |
| Output speed, fullscreen (MiB/s) | 🟢 **245** (229–249) | 218 (211–235) | 7.37 (7.09–7.78) | 158 (139–231) |
| Output speed, region (MiB/s) | 🟢 **63.8** (61.4–65.9) | 51.2 (49.1–55.8) | 7.64 (7.54–7.83) | 38.1 (34–39.9) |
| Output speed, controls (MiB/s) | 🟢 **55.1** (53.5–57.4) | 44.1 (43.3–47) | 11.2 (10.9–11.5) | 33.6 (31.1–35.6) |
| Output speed, combining (MiB/s) | 105 (100–112) | 🟢 **144** (138–157) | 13.3 (13.3–13.6) | 50 (48.1–51.6) |
| Output speed, strings (MiB/s) | 🟢 **133** (130–135) | 114 (108–118) | 86.1 (83.7–89.2) | 82.3 (79.3–83.9) |
| Output speed, images (MiB/s) | 🟢 **199** (197–206) | 162 (152–165) | 140 (133–147) | 184 (183–191) |
| CPU per MiB of output (ms) | 🟢 **6.03** (4.78–6.72) | 11.6 (11.4–12.5) | 241 (233–247) | 26.9 (21.5–27.8) |
| Idle CPU (%) | 🟢 **0** (0–0.0781) | 3.12 (2.34–3.2) | 5.47 (4.92–6.25) | 0.312 (0–1.17) |
| Memory after the run (MiB) | 27.8 (26.2–31) | 🟢 **26.2** (25.8–31.6) | 467 (458–529) | 406 (378–409) |
| Lifetime peak memory (MiB) | 🟢 **32.7** (31.1–34.4) | 35 (34.6–36.8) | 471 (463–530) | 446 (445–448) |

**SonicTerm is best in 14 of the 18 rows.** It starts a program first, prints fastest in nine of the eleven
cases, uses the least CPU both while printing and while idle, and has the lowest peak memory.

- **Letters with accents:** second. Windows Terminal reads `combining` 37% faster.
- **Unicode text:** second. Windows Terminal is ahead by 16%.
- **Answers:** SonicTerm is first at p99, by a hair. At p50 it is third, behind WezTerm and Windows Terminal.
  The ranges overlap, and WezTerm is ahead by 0.065 ms.
- **Memory after the run:** second. Windows Terminal holds 1.6 MiB less.
- **Close rows:** `wrapped` is close to Windows Terminal: the ranges overlap and the medians differ by 2%.
- **WezTerm and Rio:** here the processor stands in for the missing GPU, which is a likely reason for their
  low output speed. These numbers do not show how they do on a computer with a GPU.

### On a Mac

From [this pipeline run](https://github.com/D0n9X1n/SonicTerm/actions/runs/52471966614), job `Trial macos`.

| | SonicTerm 1.6.8 | Ghostty 1.4.0 | Alacritty 0.17.0 | WezTerm 20240203 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **266** (205–1500) | 555 (413–797) | 461 (261–851) | 322 (234–636) |
| Idle query reply, p50 (ms) | 🟢 **0.187** (0.151–0.208) | 0.19 (0.131–0.223) | 0.3 (0.253–0.4) | 22.8 (22–23.6) |
| Idle query reply, p99 (ms) | 🟢 **0.662** (0.4–1.41) | 0.985 (0.523–1.36) | 2.59 (1.33–5.83) | 31.9 (31.8–32) |
| Output speed, plain (MiB/s) | 85.8 (51.7–146) | 🟢 **97.2** (58.1–106) | 46.2 (33.3–78.5) | 22.9 (19.4–23.3) |
| Output speed, color (MiB/s) | 🟢 **71.3** (69.5–142) | 64.3 (56.4–93.3) | 58.5 (40.3–69.7) | 31.5 (28.9–32.4) |
| Output speed, unicode (MiB/s) | 🟢 **87.6** (57–132) | 71.4 (61–72.6) | 64.5 (34.6–81.2) | 22.4 (19.6–25) |
| Output speed, wrapped (MiB/s) | 🟢 **106** (58.5–144) | 78.9 (71.2–101) | 47.1 (41.8–82.6) | 22.9 (19.8–25.4) |
| Output speed, screen (MiB/s) | 🟢 **78** (58.6–148) | 72.7 (55.9–93.5) | 61.4 (47.9–67.3) | 13.8 (12.7–14.5) |
| Output speed, fullscreen (MiB/s) | 🟢 **105** (86.8–144) | 69.3 (55.7–70.6) | 53.2 (42.5–94.6) | 22.2 (19.8–24.1) |
| Output speed, region (MiB/s) | 🟢 **73.5** (69.9–146) | 60.7 (57.5–120) | 54.4 (40.8–82.4) | 21.2 (19–22.5) |
| Output speed, controls (MiB/s) | 🟢 **90** (72.5–138) | 62 (53.1–75.5) | 53.7 (33.1–56.5) | 10.8 (9.84–12.1) |
| Output speed, combining (MiB/s) | 🟢 **81.1** (56.2–108) | 14.9 (12.4–15.6) | 25.4 (20.2–32.9) | 27.1 (23.7–27.9) |
| Output speed, strings (MiB/s) | 🟢 **101** (72–157) | 87.3 (63–142) | 22 (20.3–34.9) | 64.8 (54.6–68.9) |
| Output speed, images (MiB/s) | 🟢 **94.9** (89–120) | 92.8 (62.6–136) | 48.5 (45.3–61.4) | 55 (42.5–63.6) |
| CPU per MiB of output (ms) | 🟢 **18.9** (12.5–22.3) | 30.8 (26.1–37) | 33.3 (22.4–37.3) | 63.4 (58–65.1) |
| Idle CPU (%) | 0.878 (0.723–1.06) | 🟢 **0.323** (0.294–0.735) | 0.576 (0.432–0.722) | 1.45 (1.19–1.58) |
| Memory after the run (MiB) | 49.9 (47.1–51.6) | 🟢 **46.2** (43–59.3) | 54.9 (54.6–55.2) | 73.1 (71.6–77.7) |
| Lifetime peak memory (MiB) | 🟢 **53.8** (49.5–56.2) | 110 (64.5–113) | 89.5 (88.8–89.7) | 90.3 (83.6–94.8) |

**SonicTerm is best in 15 of the 18 rows.** It starts a program first, prints fastest in ten of the eleven
cases, uses the least CPU for them, gives the quickest answers, and has the lowest peak memory.

- **Ranges:** a hosted Mac is a small, shared virtual machine, so runs differ a lot and most ranges
  overlap. A close row, such as `images` or `screen`, can turn out the other way in a single run.
- **Letters with accents:** SonicTerm reads `combining` three times as fast as WezTerm, the next one.
- **Short lines of text:** second. Ghostty is ahead by 13% in `plain`.
- **Idle CPU:** behind Ghostty and Alacritty, and ahead of WezTerm. Once its cursor rests, SonicTerm uses 0.001%,
  less than any of them.
- **Memory after the run:** second. Ghostty holds 7% less.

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
  order rotated. SonicTerm is a build of 1.6.8 made just before its release, and the others are their official builds. A run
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
