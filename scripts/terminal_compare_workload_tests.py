#!/usr/bin/env python3
"""Offline contracts of the output the terminal comparison sends, read back without a terminal."""

from __future__ import annotations

import base64
import importlib.util
from pathlib import Path
import re
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]
# The tool finds itself by this name, so each test file needs its own.
SPEC = importlib.util.spec_from_file_location("terminal_compare_for_workload_tests", ROOT / "scripts/terminal-compare.py")
compare = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = compare
SPEC.loader.exec_module(compare)
workload = compare.workload

CONTROL = re.compile(r"\x1b\[([\d;]*)([A-Za-z])")


def block(case):
    """The shortest payload of `case`, which a longer one repeats."""
    return workload.payload(case, 1)


def lines_of(case):
    lines = block(case).decode().split("\r\n")
    assert lines.pop() == "", "every line is ended"
    return lines


class WorkloadTests(unittest.TestCase):
    def test_every_case_sends_repeatable_valid_text_of_its_own(self):
        """Terminals are comparable only on the same bytes, and each case has to stress something else."""
        payloads = {case: workload.payload(case, 1 << 20) for case in workload.CASES}
        self.assertEqual(len(set(payloads.values())), len(workload.CASES))
        for case, payload in payloads.items():
            self.assertEqual(payload, workload.payload(case, 1 << 20), case)
            self.assertGreaterEqual(len(payload), 1 << 20, case)
            self.assertLess(len(payload), 3 << 20, "a case must not cost a slow terminal much more than asked")
            payload.decode("utf-8")
            self.assertNotIn(compare.QUERY, payload, "only the end of a case may ask for a reply")
        self.assertTrue(payloads["plain"].isascii())
        self.assertFalse(payloads["unicode"].isascii())

    def test_the_six_later_cases_send_half_as_much(self):
        """A terminal that reads 5 MiB/s has to finish a round of eleven cases well within its time limit."""
        sizes = {case: workload.size_bytes(case, 16) >> 20 for case in workload.CASES}
        self.assertEqual([case for case, size in sizes.items() if size == 16],
                         ["plain", "color", "unicode", "wrapped", "screen"])
        self.assertEqual([case for case, size in sizes.items() if size == 8],
                         ["fullscreen", "region", "controls", "combining", "strings", "images"])
        self.assertLess(sum(sizes.values()) / 5, 30)

    def test_every_case_leaves_the_modes_as_it_found_them(self):
        """Margins, colors or the alternate screen left behind would change what the next case measures."""
        for case in workload.CASES:
            enter, leave = workload.enter(case), workload.leave(case)
            self.assertEqual(b"\x1b[?1049h" in enter, b"\x1b[?1049l" in leave, case)
            self.assertIn(b"\x1b[r", leave, case)
            self.assertIn(b"\x1b[0m", leave, case)
            modes = re.findall(rb"\x1b\[\?\d+[hl]", workload.payload(case, 1))
            self.assertEqual(modes, [], f"{case} changes a mode that `leave` does not know")
        for case in ("screen", "fullscreen", "region", "controls"):
            self.assertIn(b"\x1b[?1049h", workload.enter(case), case)

    def test_full_screen_lines_have_mixed_lengths_and_do_not_wrap(self):
        lines = lines_of("fullscreen")
        self.assertGreater(len({len(line) for line in lines}), 40)
        self.assertTrue(all(0 < len(line) < compare.COLS and line.isprintable() for line in lines))
        self.assertLess(min(map(len, lines)), 10)
        self.assertGreater(max(map(len, lines)), 100)

    def test_a_region_scrolls_inside_margins_that_change(self):
        """Each set starts at its last row, so that every further line moves the region and nothing else."""
        text = block("region").decode()
        self.assertTrue(text.endswith("\x1b[r"), "the margins are the whole screen again")
        turns = re.findall(r"\x1b\[(\d+);(\d+)r\x1b\[(\d+);1H([^\x1b]*)", text)
        self.assertEqual("".join(f"\x1b[{top};{bottom}r\x1b[{row};1H{lines}" for top, bottom, row, lines in turns)
                         + "\x1b[r", text)
        margins = {(int(top), int(bottom)) for top, bottom, _, _ in turns}
        self.assertGreater(len(margins), 12)
        self.assertGreater(len({bottom - top for top, bottom in margins}), 8)
        for top, bottom, row, lines in turns:
            self.assertTrue(1 <= int(top) < int(bottom) <= compare.ROWS, (top, bottom))
            self.assertEqual(row, bottom)
            self.assertGreater(lines.count("\r\n"), int(bottom) - int(top) + 1, "the whole region scrolls away")
            self.assertTrue(all(len(line) < compare.COLS for line in lines.split("\r\n")))

    def test_controls_repeat_move_erase_and_style_inside_the_grid(self):
        """Terminals differ in what happens at the right edge, which is not what this case measures."""
        text, position, column, repeats, seen = block("controls").decode(), 0, 1, set(), set()
        while position < len(text):
            match = CONTROL.match(text, position)
            if match is None:
                self.assertTrue(text[position].isprintable())
                column, position = column + 1, position + 1
            else:
                number, letter = int(match[1].split(";")[-1] or 1), match[2]
                seen.add(letter)
                if letter == "H":
                    row, column = map(int, match[1].split(";"))
                    self.assertTrue(1 <= row <= compare.ROWS)
                elif letter == "b":
                    self.assertTrue(text[position - 1].isprintable(), "a repeat needs a character right before it")
                    repeats.add(number)
                    column += number
                elif letter in "CDG":
                    column = {"C": column + number, "D": column - number, "G": number}[letter]
                position = match.end()
            self.assertTrue(1 <= column <= compare.COLS, (column, position))
        self.assertGreater(len(repeats), 30)
        self.assertLessEqual({"H", "A", "B", "C", "D", "G", "J", "K", "X", "m", "b"}, seen)

    def test_combining_text_has_one_to_three_marks_on_a_letter(self):
        counts, cells = set(), set()
        for line in lines_of("combining"):
            clusters = re.findall(r"([A-Za-z ])([\u0300-\u036f]*)", line)
            self.assertEqual("".join(letter + marks for letter, marks in clusters), line)
            self.assertLess(len(clusters), compare.COLS)
            for letter, marks in clusters:
                self.assertEqual(len(set(marks)), len(marks), "the marks of a letter differ")
                counts.add(0 if letter == " " and not marks else len(marks) or None)
                cells.add(letter + marks)
        self.assertEqual(counts, {0, 1, 2, 3})
        self.assertGreater(len(cells), 200, "a cache of a few cells must not hold them all")

    def test_strings_are_ignored_ones_of_varied_length(self):
        """OSC 6 carries a document's address, which every compared terminal reads to its end and drops."""
        text = block("strings").decode()
        found = re.findall(r"\x1b\]6;([ -~]*)(\x07|\x1b\\)", text)
        self.assertEqual("".join(f"\x1b]6;{body}{end}" for body, end in found), text)
        self.assertEqual({end for _, end in found}, {"\x07", "\x1b\\"})
        self.assertGreater(len({len(body) for body, _ in found}), 40)
        self.assertLess(min(len(body) for body, _ in found), 40)
        self.assertGreater(max(len(body) for body, _ in found), 4096)

    def test_images_are_whole_silent_and_deleted_again(self):
        """An image left behind would count as memory, and a reply would be taken for the query's answer."""
        text = block("images").decode()
        commands = re.findall(r"\x1b_G([^;\x1b]*);?([A-Za-z0-9+/=]*)\x1b\\", text)
        self.assertEqual(len(re.sub(r"\x1b_G[^\x1b]*\x1b\\", "", text)), 0, "nothing but graphics commands")
        sizes, pending = set(), None
        for keys, data in commands:
            keys = dict(key.split("=") for key in keys.split(","))
            self.assertEqual(keys["q"], "2")
            self.assertLessEqual(len(data), 4096)
            if keys.get("a") == "t":
                pending, chunks = keys, []
            if keys.get("a") == "d":
                self.assertEqual((keys["d"], keys["i"]), ("I", pending["i"]))
                width, height, depth = (int(pending[key]) for key in "svf")
                self.assertTrue(all(len(chunk) == 4096 for chunk in chunks[:-1]))
                self.assertEqual(len(base64.b64decode("".join(chunks), validate=True)), width * height * depth // 8)
                sizes.add((width, height, depth))
                pending = None
            else:
                chunks.append(data)
        self.assertIsNone(pending, "the last image is deleted too")
        self.assertGreater(len(sizes), 4)
        self.assertEqual({depth for _, _, depth in sizes}, {24, 32})


if __name__ == "__main__":
    unittest.main(verbosity=2)
