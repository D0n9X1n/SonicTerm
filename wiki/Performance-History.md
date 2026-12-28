# Performance

[简体中文](Performance-History-zh-CN)

How fast SonicTerm is next to other terminals: three on a GitHub-hosted Windows machine and three on a
GitHub-hosted Mac. On each machine every terminal got the same bytes, the same grid and the same font.

## Results

🟢 marks the best median in a row. The range of all runs is in brackets. Compare numbers within one
table only, because the machines differ.

### On Windows, without a GPU

| | SonicTerm 1.6.5 | Windows Terminal 1.25 | WezTerm 20240203 | Rio 0.6.0 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **184** (179–328) | 357 (347–401) | 330 (301–336) | 322 (312–514) |
| Idle query reply, p50 (ms) | 0.228 (0.22–0.242) | 🟢 **0.21** (0.196–0.226) | 0.26 (0.23–0.297) | 0.78 (0.259–4.82) |
| Idle query reply, p99 (ms) | 0.476 (0.283–0.689) | 🟢 **0.361** (0.301–0.505) | 21.6 (20.3–24) | 12.1 (11.9–12.3) |
| Output speed, plain (MiB/s) | 🟢 **130** (125–137) | 118 (98.8–124) | 1.32 (1.25–1.37) | 70.2 (57.3–93.9) |
| Output speed, color (MiB/s) | 🟢 **62.2** (59.6–64.2) | 45.8 (42.1–46.8) | 1.53 (1.4–1.62) | 29.7 (24.5–39) |
| Output speed, unicode (MiB/s) | 🟢 **118** (101–124) | 115 (101–119) | 1.62 (1.54–1.66) | 58.7 (50.5–113) |
| Output speed, wrapped (MiB/s) | 🟢 **214** (208–222) | 212 (186–223) | 1.89 (1.78–2) | 124 (69.9–236) |
| Output speed, screen (MiB/s) | 🟢 **119** (112–124) | 100 (86.3–109) | 4.59 (4.3–4.81) | 55.3 (40.2–118) |
| CPU per MiB of output (ms) | 🟢 **10** (8.96–11.3) | 17.3 (16.4–18.1) | 1,935 (1,859–1,953) | 48 (29.2–60.4) |
| Idle CPU (%) | 🟢 **0** (0–0.0781) | 4.18 (3.67–4.53) | 1.64 (1.33–1.88) | 0.664 (0.312–0.781) |
| Memory after the run (MiB) | 24.6 (22.6–36.4) | 🟢 **24.4** (24.2–25.9) | 469 (454–483) | 364 (362–365) |
| Lifetime peak memory (MiB) | 41.7 (35.3–44.5) | 🟢 **26.3** (25.7–28.4) | 482 (476–487) | 373 (372–373) |

**SonicTerm is best in 8 of the 12 rows.** It starts a program in little more than half the time of the
next terminal, prints fastest in all five cases, and uses the least CPU both while printing and while idle.

- **Close rows:** Unicode and wrapped output, and memory after the run, are level with Windows Terminal: the
  ranges overlap and the medians differ by less than 3%.
- **Ranges:** a single slow run widens a range. Plain and colored output and the two CPU rows are the
  rows SonicTerm leads in which its range meets no other.
- **Answers:** Windows Terminal is ahead by 0.02 ms at p50 and 0.11 ms at p99.
- **Peak memory:** Windows Terminal is clearly ahead. During sustained colored output, packing
  history can fall behind, and until it catches up those rows take more room.
- **WezTerm and Rio:** here the processor stands in for the missing GPU, which is a likely reason for their
  low output speed. These numbers do not show how they do on a computer with a GPU.

### On a Mac

| | SonicTerm 1.6.5 | Ghostty 1.4.0 | Alacritty 0.17.0 | WezTerm 20240203 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **362** (182–1170) | 573 (350–1090) | 462 (288–903) | 444 (276–1130) |
| Idle query reply, p50 (ms) | 🟢 **0.179** (0.133–0.241) | 0.215 (0.127–0.262) | 0.256 (0.177–0.335) | 23.2 (12.6–24.1) |
| Idle query reply, p99 (ms) | 0.832 (0.525–2.37) | 🟢 **0.573** (0.313–1.39) | 2.07 (0.779–5.57) | 31.5 (18.2–34.9) |
| Output speed, plain (MiB/s) | 🟢 **85.4** (58.5–132) | 79.8 (59–99.8) | 44.7 (34.6–64.1) | 19.6 (16.2–22.4) |
| Output speed, color (MiB/s) | 🟢 **78.1** (42.5–130) | 76 (57.2–102) | 49 (32.1–70.7) | 28.9 (22.8–31.1) |
| Output speed, unicode (MiB/s) | 🟢 **76.4** (62.9–103) | 68.9 (43.6–119) | 47.7 (33.2–73.1) | 22.4 (17–23.8) |
| Output speed, wrapped (MiB/s) | 🟢 **86.3** (75.6–141) | 78.8 (44.6–115) | 55.4 (26.9–80.8) | 19.7 (15.7–25) |
| Output speed, screen (MiB/s) | 78.5 (63.5–121) | 🟢 **80.1** (55.9–109) | 50.4 (34.5–68.4) | 12.3 (9.3–14.6) |
| CPU per MiB of output (ms) | 🟢 **20.8** (13.8–25) | 26.1 (21–35.5) | 31 (22–37.6) | 73.6 (64.7–78.4) |
| Idle CPU (%) | 1.05 (0.084–1.25) | 🟢 **0.383** (0.228–0.428) | 0.578 (0.00949–0.814) | 1.13 (0.54–1.47) |
| Memory after the run (MiB) | 51.3 (42.4–61) | 🟢 **43.9** (42.9–45.6) | 54.6 (54.3–54.8) | 72 (67.6–75.8) |
| Lifetime peak memory (MiB) | 58.3 (54.2–68.8) | 61.4 (60.2–63) | 🟢 **54.9** (54.6–55.2) | 85.4 (75–90.7) |

**SonicTerm is best in 7 of the 12 rows.** It starts a program first, prints fastest in four of the
five cases, uses the least CPU for it, and gives the quickest typical answer.

- **Ranges:** a hosted Mac is a small, shared virtual machine, so runs differ a lot and most ranges
  overlap. A close row can turn out the other way in a single run.
- **Full-screen output:** second. Ghostty is ahead by 2%.
- **Slowest answers:** second. Ghostty is ahead at p99.
- **Idle CPU:** third, behind Ghostty and Alacritty.
- **Memory:** second in both rows. Ghostty holds less afterwards, and Alacritty peaks lower.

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
