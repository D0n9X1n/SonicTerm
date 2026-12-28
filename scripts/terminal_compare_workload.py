"""The output that `terminal-compare.py` sends to every terminal, and the modes each kind of it needs.

Everything is computed from line numbers, never drawn at random, so every terminal and every Python gets
the same bytes and `report` can check them. The texts are like what programs print, not another project's
benchmark: a terminal tuned to one fixed payload gains nothing here.
"""
import base64
import math

core = None  # `terminal-compare.py`, set by it right after loading.

CASES = ("plain", "color", "unicode", "wrapped", "screen",
         "fullscreen", "region", "controls", "combining", "strings", "images")
# These send half as much as the others, so that a terminal that reads a few MiB/s still ends its run in time.
HALVED = CASES[5:]
# How often a case is sent, one directly after the other. A processor slows down during the pause between
# two cases and needs part of a short write to speed up again, so the median of three is steady output.
WRITES = 3
# These draw over the screen, as an editor does, and leave the history alone.
ALTERNATE = ("screen", "fullscreen", "region", "controls")
WORDS = ("window", "of", "render", "queue", "a", "buffer", "session", "is", "parser", "glyph", "to", "panel",
         "in", "configuration", "row", "status", "and", "worker", "x", "timeout", "cache")
STYLES = ("1;32", "38;5;208", "4;34", "38;2;120;200;80", "7", "3;48;5;60", "1;38;2;250;90;40;48;5;17", "2;36")
ERASES = ("\x1b[K", "\x1b[7X", "\x1b[1K", "\x1b[23X", "\x1b[K", "\x1b[2K", "\x1b[X", "\x1b[J")
LETTERS = "aeiounscrzytldghkAEOUNSC"
# Accents above and below, all from the block that every font falls back for.
MARKS = "\u0301\u0308\u0323\u0302\u0304\u0331\u0303\u030c\u0327\u0300\u0306\u030a"
STRING_LENGTHS = (24, 60, 140, 380, 900, 2300, 6100)
# Width, height and bits per pixel, from an icon to a small picture.
IMAGES = ((16, 16, 32), (24, 24, 24), (32, 32, 32), (64, 40, 24), (96, 64, 32), (128, 80, 24), (160, 96, 32))
# The most base64 text one kitty graphics command may carry.
IMAGE_CHUNK = 4096


def size_bytes(case, mib):
    """How much `case` sends at least when a whole case is `mib` MiB."""
    return (mib << 20) // (2 if case in HALVED else 1)


def payload(case, least_bytes):
    """At least `least_bytes` of output: the same bytes for every terminal."""
    block = BLOCKS[case](case).encode()
    return block * max(1, math.ceil(least_bytes / len(block)))


def enter(case):
    """What puts the terminal in the state `case` starts from."""
    return b"\x1b[?1049h" if case in ALTERNATE else b"\x1b[2J\x1b[H"


def leave(case):
    """What undoes the modes `case` used: its styles, its margins and the alternate screen."""
    return b"\x1b[0m\x1b[r" + (b"\x1b[?1049l" if case in ALTERNATE else b"")


def prose(number, length):
    """`length` characters of words, which start elsewhere in the list for each `number`."""
    text = f"{number:x}"
    while len(text) < length:
        text += " " + WORDS[(number * 5 + text.count(" ") * 4) % len(WORDS)]
    return text[:length].rstrip()


def log_lines(case):
    """Lines like a log's: plain, colored word by word, in several scripts, wider than the grid, or each
    written over a row of the screen."""
    lines = []
    for number in range(512):
        text = f"{number:04} task {number % 17:02} total={number * 173:06} log data 0123456789 abcdef"
        if case == "color":
            text = "".join(f"\x1b[38;5;{(number + word) % 216 + 16}m{part} " for word, part in
                           enumerate(text.split())) + "\x1b[0m"
        elif case == "unicode":
            text += " 中文界面 日本語 e\u0301 ─│┌ 🚀"
        elif case == "wrapped":
            text = (text + " ") * 9
        lines.append(f"\x1b[{number % core.ROWS + 1};1H\x1b[2K{text}" if case == "screen" else text + "\r\n")
    return "".join(lines)


def mixed_line(number):
    """One line that ends somewhere between the first column and the one before the last."""
    return prose(number, 3 + number * 37 % (core.COLS - 5)) + "\r\n"


def fullscreen(_case):
    return "".join(map(mixed_line, range(1024)))


def region(_case):
    """Lines that scroll a part of the screen, as a log above a status line does. The part changes."""
    turns, number = [], 0
    for turn in range(48):
        top = 1 + turn * 5 % 17
        bottom = min(core.ROWS, top + 3 + turn * 7 % 23)
        count = 2 * (bottom - top) + 9
        turns.append(f"\x1b[{top};{bottom}r\x1b[{bottom};1H" + "".join(map(mixed_line, range(number, number + count))))
        number += count
    return "".join(turns) + "\x1b[r"


def controls(_case):
    """Small updates all over the screen, as a dashboard makes them. No column passes the right edge,
    where terminals differ."""
    parts = []
    for number in range(1536):
        row, column = number * 11 % core.ROWS + 1, number * 7 % 41 + 1
        word, step = WORDS[number % len(WORDS)], number % 9 + 1
        parts.append(f"\x1b[{row};{column}H\x1b[{STYLES[number % len(STYLES)]}m{word}\x1b[0m"
                     f"{'-=#. '[number % 5]}\x1b[{number * 13 % 47 + 1}b{ERASES[number // 3 % len(ERASES)]}"
                     f"\x1b[{number % 3 + 1}D{step}\x1b[{step}A\x1b[{number % 101 + 1}G\x1b[{STYLES[number * 3 % len(STYLES)]}m"
                     f"{number % 100}%\x1b[m\x1b[{step % 4 + 1}B\x1b[{step}C|")
    return "".join(parts)


def combining(_case):
    """Words whose every letter has one to three marks."""
    lines = []
    for number in range(512):
        cells = []
        for cell in range(20 + number * 29 % 91):
            first = number // 5 + cell * 7
            marks = "".join(MARKS[(first + mark * 5) % len(MARKS)] for mark in range((number + cell) % 3 + 1))
            cells.append(" " if cell % 7 == 6 else LETTERS[(number + cell * 5) % len(LETTERS)] + marks)
        lines.append("".join(cells) + "\r\n")
    return "".join(lines)


def strings(_case):
    """Addresses of documents, which a terminal reads to their end and shows nowhere."""
    return "".join(f"\x1b]6;file://host/{prose(number, STRING_LENGTHS[number % 7] + number * 31 % 97)}"
                   + ("\x1b\\" if number % 3 else "\x07") for number in range(210))


def images(_case):
    """Uploads of small pictures, each deleted before the next one. `q=2` asks for no reply, which the
    final cursor query would otherwise meet."""
    commands = []
    for number in range(1, 29):
        width, height, depth = IMAGES[number % len(IMAGES)]
        length = width * height * depth // 8
        tones = bytes(tone * (2 * number + 1) % 256 for tone in range(256))
        data = base64.b64encode((tones * (length // 256 + 1))[:length]).decode()
        chunks = [data[start:start + IMAGE_CHUNK] for start in range(0, len(data), IMAGE_CHUNK)]
        for position, chunk in enumerate(chunks):
            keys = f"a=t,f={depth},s={width},v={height},i={number},q=2" if position == 0 else "q=2"
            commands.append(f"\x1b_G{keys},m={int(position < len(chunks) - 1)};{chunk}\x1b\\")
        commands.append(f"\x1b_Ga=d,d=I,i={number},q=2\x1b\\")
    return "".join(commands)


BLOCKS = dict.fromkeys(CASES[:5], log_lines) | {
    "fullscreen": fullscreen, "region": region, "controls": controls, "combining": combining, "strings": strings,
    "images": images}
