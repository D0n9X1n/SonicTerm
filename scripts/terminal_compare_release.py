"""What a comparison must show before a version of SonicTerm is published.

`terminal-compare.py report --require-lead TAG` calls `require`. SonicTerm must be best in more rows than
every other terminal, and no row may be clearly worse than in its previous release, which runs in the
same rounds. The first rule alone would let a row that SonicTerm already loses get worse without limit.
"""
import json
import statistics

core = None  # `terminal-compare.py`, set by it right after loading.

# What a release is compared with, and in how many blocks. Fewer of either would show an easier lead.
LEAD_TERMINALS = {"macOS": ("SonicTerm", "SonicTerm previous", "Ghostty", "Alacritty", "WezTerm"),
                  "Windows": ("SonicTerm", "SonicTerm previous", "WindowsTerminal", "WezTerm", "Rio")}
LEAD_BLOCKS = 5
# So few blocks can only suspect a loss: chance alone fills all five far more often than nine of ten. Then
# both builds of SonicTerm run this many more, and the loss is decided once there are `DECIDING_BLOCKS`.
ADDED_BLOCKS, DECIDING_BLOCKS = 5, 10
# How much worse than the previous release a row may be, as a share of it, by the start of its label. The
# rows that vary most between two runs of one build have the widest limits.
LIMITS = {"Start": 0.25, "Idle query reply, p50": 0.15, "Idle query reply, p99": 0.25, "Output": 0.10,
          "CPU per": 0.10, "Idle CPU": 0.25, "Memory": 0.10, "Lifetime": 0.10}
# A row this many limits worse may have one good block more and still count: chance seldom goes so far.
SEVERE = 2
# An idle terminal uses next to nothing, so a share of it means nothing below this many percentage points.
IDLE_CPU_POINTS = 0.25
# The share of a figure that rounding can add, so that a row worse by exactly its limit is allowed.
ROUNDING = 1e-9


def require(data, rows, shared, versions, tag):
    """Print the verdict of a comparison and refuse one that does not let the release `tag` go out. `rows`
    maps a label to each ranked terminal's median and to the terminals with the best one; `shared` holds the
    blocks in which every terminal finished, and `versions` what each terminal says it is."""
    require_field(data)
    require_builds(data, versions, tag)
    # The numbers are printed first, so that a comparison that ends in a refusal still shows them.
    enough = data["blocks"] >= LEAD_BLOCKS and 2 * len(shared) > data["blocks"]
    problems = [problem for problem in (lead_problem(rows), loss_problem(data)) if problem]
    if not enough:
        print("\n**Too few blocks count to show a lead.**")
        raise core.Failed("too few blocks count to show a lead")
    if problems:
        raise core.Failed("; ".join(problems))
    print("\n**SonicTerm leads, and no row is clearly worse than in its previous release.**")


def require_field(data):
    """Refuse a comparison without a terminal that a release is compared with. The file lists only what it
    was asked to run, so a rival missing from it would otherwise pass for one that SonicTerm beat."""
    system = data.get("os", "macOS")
    missing = [name for name in LEAD_TERMINALS[system] if name not in data["terminals"]]
    if missing:
        raise core.Failed(f"a lead on {system} needs {' and '.join(missing)} in the comparison")


def require_builds(data, versions, tag):
    """Refuse a comparison that measured another build than the release or the pinned one before it. The
    column names say only what each app was meant to be."""
    pinned = pinned_previous(data.get("os", "macOS"))
    for name, expected in ("SonicTerm", tag), (core.PREVIOUS, pinned):
        if name in versions and versions[name] != expected.removeprefix("v"):
            raise core.Failed(f"{name} is {versions[name]}, but this comparison is about {expected}")


def pinned_previous(system):
    """The version of SonicTerm's previous release that the comparison on `system` downloads."""
    pins = core.PINS if system == "macOS" else core.PINS.with_name("terminal_compare_windows.json")
    return json.loads(pins.read_text())[core.PREVIOUS]["version"]


def lead_problem(rows):
    """Print how many rows each terminal is best in and where SonicTerm is not. Return what is wrong unless
    SonicTerm is best in more rows than every other terminal. Terminals that share the best median all
    count, as in the table."""
    names = list(next(iter(rows.values()))[0])
    counts = {name: sum(name in best for _, best in rows.values()) for name in names}
    print(f"\nBest rows out of {len(rows)}: " + ", ".join(f"{name} {count}" for name, count in counts.items()) + ".")
    for label, (medians, best) in rows.items():
        if "SonicTerm" not in best:
            print(f"- {label}: SonicTerm {medians['SonicTerm']:.3g}, "
                  + " and ".join(f"{name} {medians[name]:.3g}" for name in best))
    ahead = [name for name in names if name != "SonicTerm" and counts[name] >= counts["SonicTerm"]]
    if ahead:
        print(f"\n**SonicTerm does not lead:** it must be best in more rows than {' and '.join(ahead)}.")
        return "SonicTerm does not lead"
    return None


def suspected(data):
    """The rows for which a measured comparison needs more blocks of both builds of SonicTerm: none unless it is
    long enough for a release and yet too short to decide."""
    if not LEAD_BLOCKS <= data["blocks"] < DECIDING_BLOCKS:
        return []
    return [label for label, *_, worse in changes(data, both_builds(data)) if worse]


def both_builds(data):
    """The figures of each build of SonicTerm in every block that both of them finished, also when another
    terminal failed it."""
    figures = {name: {} for name in ("SonicTerm", core.PREVIOUS)}
    for record in data["records"]:
        if record["terminal"] in figures:
            figures[record["terminal"]][record["block"]] = core.table().figures(record)
    blocks = sorted(set.intersection(*map(set, figures.values())))
    return {name: [values[block] for block in blocks] for name, values in figures.items()}


def requested(data):
    """How many blocks both builds of SonicTerm were asked for, the added ones included."""
    return data["blocks"] + data.get("added_blocks", 0)


def changes(data, figures):
    """For each row its label, whether a smaller figure is better, the new and the old figures, in how many
    blocks it is worse by more than its limit, and whether that is a loss: it is in the median and in every block,
    or by more than `SEVERE` limits in the median and in all but one. Among `DECIDING_BLOCKS` or more, each may
    have one good block more.

    A hosted machine can slow one build's median by chance. It seldom slows the same build past the limit in
    nearly every block, because the builds take turns within a block."""
    spare = int(requested(data) >= DECIDING_BLOCKS)
    count = len(figures["SonicTerm"])
    for label, (_, smaller) in figures["SonicTerm"][0].items() if count else ():
        new, old = ([values[label][0] for values in figures[name]] for name in figures)
        medians = statistics.median(new), statistics.median(old)
        beyonds = [sum(beyond(label, smaller, *pair, limits=limits) for pair in zip(new, old)) for limits in (1, SEVERE)]
        worse = beyond(label, smaller, *medians) and beyonds[0] >= max(count - spare, 1) or (
            beyond(label, smaller, *medians, limits=SEVERE) and beyonds[1] >= max(count - spare - 1, 1))
        yield label, smaller, new, old, beyonds[0], worse


def loss_problem(data):
    """Print how each row changed since the previous release. Return what is wrong if one is clearly worse, or if
    one is suspected to be and the added blocks that decide it are missing. Only one block of either build may be
    missing, because a loss is judged by how many blocks show it."""
    figures, wanted = both_builds(data), requested(data)
    count = len(figures["SonicTerm"])
    if count < max(wanted - 1, 1):
        print(f"\nBoth builds of SonicTerm finished only {count} of {wanted} blocks.")
        return "too few blocks have both builds of SonicTerm"
    if data.get("added_blocks"):
        print(f"\nFive rounds suspected a loss since the previous release in {', '.join(data['suspected'])}, so "
              f"{data['added_blocks']} more rounds of only SonicTerm and {core.PREVIOUS} followed. All {wanted} decide "
              f"about losses; the table above has the first {data['blocks']}.")
    decides = wanted >= DECIDING_BLOCKS
    print(f"\n| Compared with {core.PREVIOUS} | Change | Worse in |\n|---|---|---|")
    clear, notes = [], []
    for label, smaller, new, old, past_limit, worse in changes(data, figures):
        medians = statistics.median(new), statistics.median(old)
        change = f"{100 * (medians[0] / medians[1] - 1):+.1f}%" if medians[1] else f"{medians[0] - medians[1]:+.3g}"
        behind = sum(value > before if smaller else value < before for value, before in zip(new, old))
        print(f"| {label} | {change} | {behind} of {count} blocks |")
        if not beyond(label, smaller, *medians):
            continue
        verdict = ("can be chance" if not worse else "**stops the release**" if decides else
                   "five more rounds must decide")
        notes.append(f"- {label}: {medians[0]:.3g}, was {medians[1]:.3g}; so in {past_limit} of {count} blocks, which {verdict}")
        if worse:
            clear.append(label)
    print(f"\nWorse than {core.PREVIOUS} by more than the limit:" + ("\n" + "\n".join(notes) if notes else " no row."))
    if clear and not decides:
        return f"a suspected loss needs {ADDED_BLOCKS} more rounds of both builds: {', '.join(clear)}"
    return f"clearly worse than the previous release: {', '.join(clear)}" if clear else None


def beyond(label, smaller, new, old, limits=1):
    """Whether `new` is worse than `old` by more than `limits` times the row's limit."""
    limit = limits * next(limit for start, limit in LIMITS.items() if label.startswith(start))
    if label.startswith("Idle CPU") and new - old <= limits * IDLE_CPU_POINTS + ROUNDING:
        return False
    worse = new - old if smaller else old - new
    return worse > old * (limit + ROUNDING)
