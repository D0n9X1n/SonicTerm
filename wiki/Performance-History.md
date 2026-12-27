# Performance

[简体中文](Performance-History-zh-CN)

How fast SonicTerm is next to other terminals: Windows Terminal on a GitHub-hosted Windows machine,
and three terminals on a GitHub-hosted Mac. On each machine every terminal got the same bytes, the same
grid and the same font.

## Results

🟢 marks the best median in a row. The range of all runs is in brackets. Compare numbers within one
table only, because the machines differ.

### On Windows, without a GPU

| | SonicTerm 1.6.5 | Windows Terminal 1.25 |
| --- | ---: | ---: |
| Start to program running (ms) | 🟢 **185** (181–330) | 361 (346–383) |
| Idle query reply, p50 (ms) | 0.232 (0.228–0.254) | 🟢 **0.211** (0.21–0.231) |
| Idle query reply, p99 (ms) | 🟢 **0.43** (0.386–0.52) | 0.436 (0.349–0.752) |
| Output speed, plain (MiB/s) | 🟢 **118** (116–123) | 112 (104–114) |
| Output speed, color (MiB/s) | 🟢 **54** (52.3–56.1) | 40.8 (36.5–42.7) |
| Output speed, unicode (MiB/s) | 🟢 **106** (87.7–117) | 103 (97.4–106) |
| Output speed, wrapped (MiB/s) | 192 (188–198) | 🟢 **197** (182–214) |
| Output speed, screen (MiB/s) | 🟢 **104** (99.7–110) | 86.1 (83.3–91.9) |
| CPU per MiB of output (ms) | 🟢 **11.3** (9.74–12.9) | 18.5 (17.7–19.9) |
| Idle CPU (%) | 🟢 **0** (0–0.0781) | 4.22 (3.98–4.77) |
| Memory after the run (MiB) | 24.7 (22.5–36.2) | 🟢 **24.5** (24.4–26.1) |
| Lifetime peak memory (MiB) | 39.3 (35.6–44.3) | 🟢 **26.4** (25.7–26.7) |

**SonicTerm is ahead in 8 of the 12 rows.** The clear wins, where the ranges do not meet, are start,
plain, colored and full-screen output, and CPU both while printing and while idle.

- **Close rows:** wrapped and Unicode output, the slowest answers and memory after the run are level: the
  ranges overlap and the medians differ by 3% or less.
- **Typical answers:** Windows Terminal is ahead by 0.02 ms.
- **Peak memory:** Windows Terminal is clearly ahead. During sustained colored output, packing
  history can fall behind, and until it catches up those rows take more room.

### On a Mac

| | SonicTerm 1.6.5 | Ghostty 1.4.0 | Alacritty 0.17.0 | WezTerm 20240203 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 🟢 **314** (217–1340) | 499 (390–1140) | 379 (258–706) | 363 (217–621) |
| Idle query reply, p50 (ms) | 🟢 **0.197** (0.168–0.23) | 0.238 (0.183–0.258) | 0.306 (0.234–0.339) | 23.1 (22.3–24.5) |
| Idle query reply, p99 (ms) | 1.11 (0.716–2) | 🟢 **0.706** (0.491–1.86) | 1.96 (1.31–5.31) | 32.4 (31.6–33.2) |
| Output speed, plain (MiB/s) | 🟢 **112** (65–130) | 70.9 (55.7–106) | 50.4 (33.8–77.8) | 22.4 (12.6–24.4) |
| Output speed, color (MiB/s) | 🟢 **88.6** (75.7–132) | 73.8 (51.9–98.2) | 54.4 (38.8–81.9) | 29.6 (24–35.1) |
| Output speed, unicode (MiB/s) | 🟢 **77.1** (50.6–109) | 61.7 (56.8–104) | 53.5 (43.6–69.5) | 22.9 (18.8–27.1) |
| Output speed, wrapped (MiB/s) | 🟢 **86.7** (69.6–134) | 74.6 (49.3–112) | 63.9 (40.8–81.9) | 23.3 (19.4–25.8) |
| Output speed, screen (MiB/s) | 🟢 **87.7** (80.6–139) | 65.9 (55.3–112) | 52.5 (45–70.8) | 13.7 (11–15.5) |
| CPU per MiB of output (ms) | 🟢 **19.6** (14.3–22.5) | 29.8 (21.6–37.5) | 30.2 (21.7–33.9) | 66.2 (56.8–88.8) |
| Idle CPU (%) | 1.17 (0.825–1.49) | 🟢 **0.42** (0.0981–0.561) | 0.619 (0.436–0.829) | 1.26 (0.927–1.61) |
| Memory after the run (MiB) | 48 (43.5–61.6) | 🟢 **43.8** (42.9–45.9) | 54.9 (54.4–55.1) | 72.5 (66.5–77.9) |
| Lifetime peak memory (MiB) | 59.4 (54.8–65.4) | 61.8 (60.6–63) | 🟢 **55.1** (54.7–55.3) | 84.3 (76.6–92.8) |

**SonicTerm is best in 8 of the 12 rows.** It starts a program first, prints fastest in all five
cases, uses the least CPU for it, and gives the quickest typical answer.

- **Ranges:** a hosted Mac is a small, shared virtual machine, so runs differ a lot and most ranges
  overlap. A close row can turn out the other way in a single run.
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
- **History is packed.** A row that leaves the screen is stored in about one byte for each
  character, in the buffers of the oldest row that history gives up.
- **Output arrives in batches.** The reader gathers what is ready and hands it over at once when
  the program pauses, so a flood is cheap and an echo is not held back.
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
  order rotated. SonicTerm was built from the commit released as 1.6.5; the others are their
  official builds. A run counts only if the grid never changed
  and every question was answered; all did.
- **Drawing:** WezTerm drew through Metal instead of its default, OpenGL. A hosted Mac has no accelerated
  OpenGL, and kitty, which draws with nothing else, was left out.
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
