# Performance

[简体中文](Performance-History-zh-CN)

How fast SonicTerm is next to other terminals: three on a GitHub-hosted Windows machine and three on a
GitHub-hosted Mac. On each machine every terminal got the same bytes, the same grid and the same font.

## Results

🟢 marks the best median in a row. The range of all runs is in brackets. Compare numbers within one
table only, because the machines differ.

### On Windows, without a GPU

| | SonicTerm 1.6.6 | Windows Terminal 1.25 | WezTerm 20240203 | Rio 0.6.0 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **128** (121–254) | 233 (209–289) | 205 (186–262) | 211 (201–392) |
| Idle query reply, p50 (ms) | 0.109 (0.105–0.118) | 0.107 (0.0997–0.12) | 🟢 **0.098** (0.0929–0.107) | 0.162 (0.142–0.213) |
| Idle query reply, p99 (ms) | 0.182 (0.154–0.272) | 🟢 **0.17** (0.144–0.934) | 0.344 (0.251–0.515) | 7.45 (7.11–15.8) |
| Output speed, plain (MiB/s) | 🟢 **232** (214–247) | 222 (211–246) | 7.1 (6.59–7.31) | 160 (138–184) |
| Output speed, color (MiB/s) | 🟢 **103** (97.7–106) | 84.7 (81–90.3) | 8.26 (7.66–8.63) | 67 (54.2–77.6) |
| Output speed, unicode (MiB/s) | 🟢 **206** (166–226) | 198 (189–213) | 8.54 (8.13–8.96) | 151 (134–230) |
| Output speed, wrapped (MiB/s) | 402 (376–428) | 🟢 **412** (377–448) | 11 (10.1–11.2) | 318 (251–407) |
| Output speed, screen (MiB/s) | 🟢 **212** (198–223) | 181 (168–202) | 29.7 (28.2–30.6) | 134 (119–213) |
| CPU per MiB of output (ms) | 🟢 **5.36** (4.29–6.82) | 8.67 (7.6–9.16) | 257 (252–277) | 16.4 (12.5–19.5) |
| Idle CPU (%) | 🟢 **0** (0–0.156) | 2.81 (2.5–3.12) | 5.78 (4.61–6.09) | 0.469 (0–0.703) |
| Memory after the run (MiB) | 🟢 **24.3** (21.8–25.9) | 24.7 (24.4–26.3) | 445 (440–448) | 363 (363–364) |
| Lifetime peak memory (MiB) | 🟢 **25.6** (24.7–27.7) | 26.3 (25.5–26.7) | 449 (447–450) | 372 (371–374) |

**SonicTerm is best in 9 of the 12 rows.** It starts a program first, prints fastest in four of the five
cases, uses the least CPU both while printing and while idle, and takes the least memory.

- **Close rows:** Unicode, plain and wrapped output, typical answers and both memory rows are close to Windows
  Terminal: the ranges overlap and the medians differ by less than 5%.
- **Wrapped output:** second. Windows Terminal is ahead by 2%.
- **Answers:** WezTerm is ahead by 0.01 ms at p50, and Windows Terminal by 0.01 ms at p99.
- **WezTerm and Rio:** here the processor stands in for the missing GPU, which is a likely reason for their
  low output speed. These numbers do not show how they do on a computer with a GPU.

### On a Mac

| | SonicTerm 1.6.6 | Ghostty 1.4.0 | Alacritty 0.17.0 | WezTerm 20240203 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **351** (218–477) | 534 (345–654) | 482 (274–679) | 392 (314–535) |
| Idle query reply, p50 (ms) | 🟢 **0.155** (0.112–0.164) | 0.201 (0.158–0.238) | 0.254 (0.228–0.277) | 23.7 (21.3–24.2) |
| Idle query reply, p99 (ms) | 0.768 (0.513–1.06) | 🟢 **0.535** (0.367–1.37) | 1.68 (1.09–3.53) | 31.3 (27.3–33.8) |
| Output speed, plain (MiB/s) | 🟢 **90.6** (53.9–131) | 73.2 (33–96.7) | 51.3 (30.4–59.2) | 22.6 (18.8–23.6) |
| Output speed, color (MiB/s) | 🟢 **90.3** (73.6–104) | 76.6 (56.4–109) | 48.9 (34.5–65.1) | 29.6 (20.3–33.5) |
| Output speed, unicode (MiB/s) | 🟢 **80.5** (64.1–99.9) | 76.1 (56.4–99) | 40.6 (34.9–63.5) | 23 (14.8–24.2) |
| Output speed, wrapped (MiB/s) | 🟢 **87.2** (76.9–117) | 61.6 (53.6–119) | 43.1 (32.3–63.3) | 20.2 (15.8–24.9) |
| Output speed, screen (MiB/s) | 🟢 **85.6** (56.7–119) | 73.2 (37.5–121) | 43.7 (36–57.4) | 12.9 (10–14.5) |
| CPU per MiB of output (ms) | 🟢 **19.7** (16.7–22.9) | 29.8 (20.5–38.6) | 34.2 (25.6–45.7) | 69.4 (59.3–92) |
| Idle CPU (%) | 1.07 (0.748–1.42) | 🟢 **0.293** (0.0596–0.462) | 0.581 (0.0991–0.906) | 1.24 (0.6–1.4) |
| Memory after the run (MiB) | 47.1 (46.2–48.9) | 🟢 **43.2** (42.9–46.5) | 54.6 (54.3–55.1) | 74.9 (69.3–77.9) |
| Lifetime peak memory (MiB) | 🟢 **47.9** (46.7–49.1) | 61.2 (60.5–62.3) | 55 (54.6–55.4) | 85.2 (82.8–89.9) |

**SonicTerm is best in 9 of the 12 rows.** It starts a program first, prints fastest in all five cases, uses
the least CPU for it, gives the quickest typical answer, and has the lowest peak memory.

- **Ranges:** a hosted Mac is a small, shared virtual machine, so runs differ a lot and most ranges
  overlap. A close row can turn out the other way in a single run.
- **Slowest answers:** second. Ghostty is ahead at p99.
- **Idle CPU:** third, behind Ghostty and Alacritty.
- **Memory after the run:** second. Ghostty holds less.

## What the rows mean

- **Start to program running:** from launching the app to the first line of a program in its window.
- **Query reply:** how long the terminal takes to answer a question from a program while it is
  otherwise idle. `p50` is the middle answer; 99 in a hundred are no slower than `p99`.
- **Output speed:** how fast a program can print. `plain` is short lines of text, `color` has many
  colors and styles, `unicode` mixes scripts, wide characters and accents, `wrapped` has lines
  longer than the window, and `screen` rewrites a full screen in place, as an editor does.
- **CPU per MiB of output:** the work behind that speed, which costs battery.
- **Idle CPU:** an open window with nothing happening.
- **Memory:** what the app's own process holds after 80 MiB of output, and the most it ever held.

## Why it is fast

- **Text is handled in runs.** A stretch of printable text, a color change or a cursor move is
  read as one unit, and a run of characters is written into its row in one step.
- **A row knows itself.** It remembers where its text ends and whether it holds anything special,
  so scrolling a row away or erasing it does not read it again.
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
- **Work:** 300 questions, 4 seconds of idling (20 on Windows) and five kinds of output of 16 MiB each. Every
  terminal got the same bytes.
- **Runs:** 10 rounds in one session on each machine. Every terminal ran once in each round, and the
  order rotated. SonicTerm is the published release and the others are their official builds. A run
  counts only if the grid never changed and every question was answered; all did.
- **Drawing on the Mac:** WezTerm drew through Metal instead of its default, OpenGL. A hosted Mac has no
  accelerated OpenGL, and kitty, which draws with nothing else, was left out.
- **Drawing on Windows:** every terminal drew in software. WezTerm used WebGpu instead of its default,
  because the machine has only an old OpenGL. Alacritty as released needs a newer one and was left out.
- **CPU and memory:** the terminal's own process, without helper processes or the window server.

[Development and Release](Development-and-Release#comparing-with-other-terminals) has the commands
and the exact setup.

## What it does not show

- **A key press to the screen.** A result ends when the terminal answers a program. It covers
  reading and interpreting output, not drawing it.
- **Other computers.** The order can differ on another machine, most of all on one with a real GPU.
  Linux is not covered here.
- **Equal history.** Each terminal was asked for 8,000 rows. Ghostty counts bytes, so it can keep more.
- **A difference you will notice every day.** Few programs print faster than any of these terminals
  can read.
