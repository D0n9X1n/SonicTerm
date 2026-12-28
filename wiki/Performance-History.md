# Performance

[简体中文](Performance-History-zh-CN)

How fast SonicTerm is next to other terminals: three on a GitHub-hosted Windows machine and three on a
GitHub-hosted Mac. On each machine every terminal got the same bytes, the same grid and the same font.

## Results

🟢 marks the best median in a row. The range of all runs is in brackets. Compare numbers within one
table only, because the machines differ.

Both tables come from ten rounds of twelve rows. The comparison now runs five rounds and has six more output
rows, which these tables do not show; [What the rows mean](#what-the-rows-mean) describes them.

### On Windows, without a GPU

| | SonicTerm 1.6.6 | Windows Terminal 1.25 | WezTerm 20240203 | Rio 0.6.0 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **146** (139–277) | 279 (265–390) | 241 (234–260) | 253 (248–438) |
| Idle query reply, p50 (ms) | 0.148 (0.143–0.169) | 0.144 (0.142–0.151) | 🟢 **0.13** (0.128–0.131) | 0.242 (0.222–0.256) |
| Idle query reply, p99 (ms) | 🟢 **0.238** (0.215–0.877) | 0.287 (0.208–0.455) | 0.399 (0.357–0.555) | 9.08 (8.43–13.1) |
| Output speed, plain (MiB/s) | 🟢 **162** (137–168) | 157 (151–162) | 5.02 (4.83–5.24) | 99.2 (83.9–111) |
| Output speed, color (MiB/s) | 🟢 **78.4** (75.7–81) | 62.6 (54.6–67) | 5.99 (5.84–6.12) | 45 (36.2–47.9) |
| Output speed, unicode (MiB/s) | 🟢 **158** (153–162) | 136 (123–150) | 5.8 (5.7–5.96) | 107 (89.3–167) |
| Output speed, wrapped (MiB/s) | 🟢 **281** (268–289) | 272 (255–284) | 7.35 (7.08–7.41) | 169 (160–315) |
| Output speed, screen (MiB/s) | 🟢 **151** (145–156) | 126 (116–134) | 19.8 (18.9–20.6) | 87.3 (71.2–154) |
| CPU per MiB of output (ms) | 🟢 **7.6** (5.85–8.57) | 12.9 (11.9–13.2) | 377 (369–381) | 29 (18.3–30.4) |
| Idle CPU (%) | 🟢 **0** (0–0.0781) | 3.44 (3.2–3.67) | 5.55 (5.16–6.41) | 0.625 (0.0781–0.781) |
| Memory after the run (MiB) | 🟢 **23.9** (22.2–24.4) | 24.9 (24.4–26.3) | 449 (444–453) | 364 (363–365) |
| Lifetime peak memory (MiB) | 🟢 **25.1** (24.8–26.4) | 26.4 (25.7–26.9) | 450 (449–454) | 372 (372–373) |

**SonicTerm is best in 11 of the 12 rows.** It starts a program first, prints fastest in all five cases, uses
the least CPU both while printing and while idle, and takes the least memory.

- **Close rows:** plain and wrapped output and both memory rows are close to Windows Terminal: the ranges
  overlap and the medians differ by 3% to 5%.
- **Typical answers:** third. WezTerm is ahead by 0.02 ms at p50, and Windows Terminal by less than 0.01 ms.
- **WezTerm and Rio:** here the processor stands in for the missing GPU, which is a likely reason for their
  low output speed. These numbers do not show how they do on a computer with a GPU.

### On a Mac

| | SonicTerm 1.6.6 | Ghostty 1.4.0 | Alacritty 0.17.0 | WezTerm 20240203 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **332** (197–1,080) | 493 (347–1,430) | 409 (337–984) | 338 (233–771) |
| Idle query reply, p50 (ms) | 🟢 **0.171** (0.126–0.212) | 0.196 (0.146–0.26) | 0.288 (0.183–0.334) | 23.3 (13.1–23.8) |
| Idle query reply, p99 (ms) | 🟢 **0.689** (0.483–1.07) | 0.758 (0.451–4.02) | 2.49 (1.38–10.2) | 31.5 (23.1–34) |
| Output speed, plain (MiB/s) | 🟢 **87** (63.3–114) | 64.2 (51.7–99.9) | 47.6 (32–76) | 20.6 (16.3–25.2) |
| Output speed, color (MiB/s) | 🟢 **82** (50.5–114) | 63.5 (43.5–103) | 48.6 (40–80.3) | 29.9 (21.3–35.6) |
| Output speed, unicode (MiB/s) | 🟢 **67.2** (55.4–101) | 65.4 (50.5–110) | 43.4 (35.7–73.3) | 20.2 (15.8–26.5) |
| Output speed, wrapped (MiB/s) | 🟢 **83.1** (69.5–134) | 74.6 (62.6–91.1) | 45.7 (36–81.7) | 20.9 (16.7–27.1) |
| Output speed, screen (MiB/s) | 🟢 **76.7** (59.2–118) | 65.5 (54.2–90) | 49.7 (35.1–76.3) | 12.5 (10.2–15.8) |
| CPU per MiB of output (ms) | 🟢 **22.2** (15–23.1) | 31.7 (23.2–35.1) | 31.5 (20.3–39.6) | 73.4 (54.8–81.6) |
| Idle CPU (%) | 1.11 (0.166–1.66) | 🟢 **0.366** (0.111–0.448) | 0.612 (0.0191–0.727) | 1.11 (0.906–1.4) |
| Memory after the run (MiB) | 46.4 (45.1–48.2) | 🟢 **44.1** (42.8–45.6) | 54.5 (54.2–54.9) | 74.8 (64.5–81.4) |
| Lifetime peak memory (MiB) | 🟢 **47.1** (45.1–48.3) | 62.2 (60.3–62.9) | 54.7 (54.4–55.2) | 85 (80.2–89.6) |

**SonicTerm is best in 10 of the 12 rows.** It starts a program first, prints fastest in all five cases, uses
the least CPU for it, gives the quickest answers, and has the lowest peak memory.

- **Ranges:** a hosted Mac is a small, shared virtual machine, so runs differ a lot and most ranges
  overlap. A close row, such as Unicode output or the start, can turn out the other way in a single run.
- **Idle CPU:** behind Ghostty and Alacritty, and level with WezTerm.
- **Memory after the run:** second. Ghostty holds 5% less.

## What the rows mean

- **Start to program running:** from launching the app to the first line of a program in its window.
- **Query reply:** how long the terminal takes to answer a question from a program while it is
  otherwise idle. `p50` is the middle answer; 99 in a hundred are no slower than `p99`.
- **Output speed:** how fast a program can print. `plain` is short lines of text, `color` has many
  colors and styles, `unicode` mixes scripts, wide characters and accents, `wrapped` has lines
  longer than the window, and `screen` rewrites a full screen in place, as an editor does.
- **Output speed, not in the tables above:** `fullscreen` scrolls the whole screen of a full-screen program,
  and `region` a part of it. `controls` moves, erases, styles and repeats characters, `combining` puts one to
  three accents on each letter, `strings` sends messages that no terminal shows, and `images` uploads and
  deletes small images. A terminal without kitty graphics only skips those images.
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
- **Work for these tables:** 300 questions, 4 seconds of idling (20 on Windows) and five kinds of output of 16 MiB each. Every
  terminal got the same bytes.
- **Runs for these tables:** 10 rounds in one session on each machine. Every terminal ran once in each round, and the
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
  reading and interpreting output, not drawing it. The answer proves the output was consumed, not shown.
- **Other computers.** The order can differ on another machine, most of all on one with a real GPU.
  Linux is not covered here.
- **Equal history.** Each terminal was asked for 8,000 rows. Ghostty counts bytes, so it can keep more.
- **A difference you will notice every day.** Few programs print faster than any of these terminals
  can read.
