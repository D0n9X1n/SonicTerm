# Performance

[简体中文](Performance-History-zh-CN)

How fast SonicTerm is next to four other terminals, measured with the same bytes, the same grid
and the same font on one Mac.

## Results

| | SonicTerm 1.6.4 | Ghostty 1.4.0 | kitty 0.51.1 | Alacritty 0.17.0 | WezTerm 20240203 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Start to program running (ms) | **150** (141–166) | 282 (265–295) | 439 (415–521) | 262 (237–281) | 190 (176–221) |
| Idle query reply, p50 (ms) | **0.0461** (0.043–0.0489) | 0.16 (0.111–0.173) | 0.0651 (0.0543–0.0823) | 0.0572 (0.0535–0.071) | 4.57 (3.81–4.59) |
| Idle query reply, p99 (ms) | **0.177** (0.157–0.234) | 0.259 (0.232–0.283) | 0.543 (0.339–1.07) | 0.571 (0.251–2.12) | 4.7 (3.91–4.79) |
| Output speed, plain (MiB/s) | **260** (194–310) | 239 (166–268) | 104 (97.3–109) | 121 (96.8–128) | 34.9 (34.6–35.2) |
| Output speed, color (MiB/s) | **232** (177–251) | 174 (146–180) | 99.1 (92.1–101) | 136 (117–145) | 49.4 (48.2–51.2) |
| Output speed, unicode (MiB/s) | **237** (190–288) | 226 (171–295) | 106 (93.4–111) | 132 (128–136) | 34.8 (33.7–35.3) |
| Output speed, wrapped (MiB/s) | **281** (246–318) | 246 (197–271) | 132 (109–143) | 137 (117–149) | 37.1 (34.9–37.4) |
| Output speed, screen (MiB/s) | **267** (229–310) | 245 (160–276) | 134 (116–140) | 131 (113–139) | 20.6 (20.4–21) |
| CPU per MiB of output (ms) | 8.15 (7.43–9.48) | 10.5 (8.97–12.4) | 10.5 (9.89–10.8) | **8.06** (7.79–8.41) | 37.9 (36.7–38.6) |
| Idle CPU (%) | 0.117 (0.0828–0.142) | 0.396 (0.334–0.453) | 0.227 (0.194–0.314) | **0.0445** (0.0318–0.0547) | 0.354 (0.339–0.792) |
| Memory after the run (MiB) | **90.9** (89.2–110) | 193 (192–193) | 250 (248–252) | 105 (104–107) | 263 (254–272) |
| Lifetime peak memory (MiB) | 268 (267–271) | **210** (208–211) | 250 (248–252) | 286 (284–290) | 269 (261–278) |

Bold is the best median in its row. The range of all runs is in brackets.

**SonicTerm is best in 9 of the 12 rows.** It starts a program first, answers first, prints fastest in
all five cases and holds the least memory afterwards.

- **Output speed:** Ghostty is close, most of all with plain and Unicode text. Their ranges overlap, so
  either can win a single run.
- **CPU:** second in both rows, behind Alacritty. For output the two are about equal.
- **Peak memory:** third. The graphics driver sets aside memory for a window's first frames, and
  gives it back about a second later. Ghostty and kitty peak lower.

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

- **Machine:** Apple M3 Pro, macOS 27.2.1, plugged in, with its usual background apps running.
- **Setup:** 120×32 cells, Menlo 13 with the font's own line height, 8,000 history rows, and each
  terminal's defaults otherwise.
- **Work:** 300 questions, 4 seconds of idling and five kinds of output of 16 MiB each. Every
  terminal got the same bytes.
- **Runs:** 10 for each terminal, on the same day. SonicTerm ran on its own
  after the others, with a newer version of the tool, which no longer counts its own copy of
  the data, about 1% of the fastest result. The others are their official builds. A run counts only if the
  grid never changed and every question was answered.
- **CPU and memory:** the terminal's own process, without helper processes or the window server.

[Development and Release](Development-and-Release#comparing-with-other-terminals) has the commands
and the exact setup.

## What it does not show

- **A key press to the screen.** A result ends when the terminal answers a program. It covers
  reading and interpreting output, not drawing it.
- **Other computers.** The order can differ on another Mac, and Windows and Linux were not compared.
- **Equal history.** Each terminal was asked for 8,000 rows. Ghostty counts bytes, so it can keep more.
- **A difference you will notice every day.** Few programs print faster than any of these terminals
  can read.
