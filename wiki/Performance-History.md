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
| Start to program running (ms) | 🟢 **191** (188–217) | 371 (359–388) |
| Idle query reply, p50 (ms) | 0.248 (0.241–0.271) | 🟢 **0.231** (0.222–0.247) |
| Idle query reply, p99 (ms) | 0.462 (0.434–0.594) | 🟢 **0.455** (0.397–0.68) |
| Output speed, plain (MiB/s) | 🟢 **118** (116–122) | 110 (104–117) |
| Output speed, color (MiB/s) | 🟢 **53.5** (52.2–55.3) | 39.8 (37.5–43.3) |
| Output speed, unicode (MiB/s) | 102 (93.6–112) | 🟢 **105** (101–108) |
| Output speed, wrapped (MiB/s) | 🟢 **194** (187–198) | 192 (190–213) |
| Output speed, screen (MiB/s) | 🟢 **104** (101–108) | 85.2 (79.9–92.3) |
| CPU per MiB of output (ms) | 🟢 **11.8** (10.3–14.4) | 17.8 (16.6–19.9) |
| Idle CPU (%) | 🟢 **0** (0–0.156) | 4.14 (3.9–4.84) |
| Memory after the run (MiB) | 🟢 **24.3** (22.4–36.3) | 24.6 (24.3–26.3) |
| Lifetime peak memory (MiB) | 41.5 (36–43.9) | 🟢 **26.3** (25.8–26.6) |

**SonicTerm is ahead in 8 of the 12 rows.** The clear wins, where the ranges do not meet, are start,
colored and full-screen output, and CPU both while printing and while idle.

- **Close rows:** wrapped and Unicode output, the slowest answers and memory after the run are level: the
  ranges overlap and the medians differ by 3% or less. SonicTerm leads plain output, by a little.
- **Typical answers:** Windows Terminal is ahead by 0.02 ms.
- **Peak memory:** Windows Terminal is clearly ahead. SonicTerm keeps colored history as full cells
  until the output pauses, which takes more room for a while.

### On a Mac

| | SonicTerm 1.6.4 | Ghostty 1.4.0 | Alacritty 0.17.0 | WezTerm 20240203 |
| --- | ---: | ---: | ---: | ---: |
| Start to program running (ms) | 434 (306–1380) | 437 (260–637) | 337 (211–655) | 🟢 **300** (180–544) |
| Idle query reply, p50 (ms) | 🟢 **0.169** (0.0994–0.202) | 0.179 (0.097–0.211) | 0.221 (0.133–0.251) | 23.2 (12.7–23.9) |
| Idle query reply, p99 (ms) | 0.574 (0.344–1.32) | 🟢 **0.532** (0.196–1.71) | 1.52 (0.693–2.47) | 31.8 (18.3–32.9) |
| Output speed, plain (MiB/s) | 🟢 **103** (61.1–141) | 73.7 (58.3–123) | 61.1 (43–68) | 20.7 (18.9–25.3) |
| Output speed, color (MiB/s) | 🟢 **96.7** (79.2–129) | 68.3 (46.6–108) | 61.9 (39.6–83.1) | 28.6 (23–36.5) |
| Output speed, unicode (MiB/s) | 🟢 **82.4** (42.4–112) | 73.6 (40.2–122) | 64.8 (43.7–70.3) | 23.5 (16.8–25.6) |
| Output speed, wrapped (MiB/s) | 🟢 **112** (86.9–133) | 82.8 (56.9–124) | 62.3 (39.1–94.4) | 22.6 (16.3–26.6) |
| Output speed, screen (MiB/s) | 🟢 **115** (79.8–141) | 82 (61.2–122) | 58.5 (46–71.4) | 13.3 (9.94–15.2) |
| CPU per MiB of output (ms) | 🟢 **17.9** (13.5–24) | 26.7 (17.2–36.9) | 24.7 (19.1–36.3) | 65.7 (55.3–77.4) |
| Idle CPU (%) | 0.658 (0.0587–1.32) | 🟢 **0.26** (0.158–0.408) | 0.501 (0.0032–0.607) | 0.949 (0.53–1.52) |
| Memory after the run (MiB) | 53.2 (42.6–63.1) | 🟢 **43.9** (42.5–46.2) | 54.6 (54.3–55) | 74.4 (66–79.5) |
| Lifetime peak memory (MiB) | 59.8 (55.7–67.2) | 61.2 (60.4–63) | 🟢 **54.8** (54.6–55.3) | 85.1 (78.4–91.3) |

**SonicTerm is best in 7 of the 12 rows.** It prints fastest in all five cases, uses the least CPU
for it, and gives the quickest typical answer.

- **Ranges:** a hosted Mac is a small, shared virtual machine, so runs differ a lot and most ranges
  overlap. A close row can turn out the other way in a single run.
- **Start:** third. WezTerm and Alacritty start a program sooner, and Ghostty takes as long as SonicTerm.
- **Slowest answers:** Ghostty is slightly ahead at p99.
- **Idle CPU:** third, behind Ghostty and Alacritty.
- **Memory:** second in both rows. Ghostty holds less afterwards, and Alacritty peaks lower.

## What the rows mean

- **Start to program running:** from launching the app to the first line of a program in its window.
- **Query reply:** how long the terminal takes to answer a question from a program while it is
  otherwise idle. `p50` is the middle answer, `p99` the slowest one in a hundred.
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
- **Work:** 300 questions, 4 seconds of idling and five kinds of output of 16 MiB each. Every
  terminal got the same bytes.
- **Runs:** 10 rounds in one session on each machine. Every terminal ran once in each round, and the
  order rotated. SonicTerm is the published release on the Mac and a build of 1.6.5 made before its
  release on Windows; the others are their official builds. A run counts only if the grid never changed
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
