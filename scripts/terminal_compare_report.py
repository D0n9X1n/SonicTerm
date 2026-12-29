"""The table of a comparison: `terminal-compare.py report` calls `report`.

A file is read only when it holds the whole comparison it states, so a table never rests on a run that was
lost, repeated or made with another setup.
"""
import json
import statistics

core = None  # `terminal-compare.py`, set by it right after loading.


def check_document(data):
    """Refuse a file that is not the whole requested comparison; return each terminal's version."""
    try:
        samples, mib = data["setup"]["samples"], data["setup"]["mib"]
        idle_s, rest_after_s = data["setup"]["idle_s"], data["setup"]["rest_after_s"]
        if data["setup"] != core.setup_of(samples, mib, data.get("os", "macOS"), idle_s, rest_after_s) or samples < core.MIN_SAMPLES or mib < 1:
            raise core.Failed("the file states another setup than this version measures")
        if len(data["terminals"]) != len(set(data["terminals"])):
            raise core.Failed("the file lists a terminal twice")
        wanted = {(name, block) for name in data["terminals"] for block in range(data["blocks"])} | {
            (name, data["blocks"] + block) for name in ("SonicTerm", core.PREVIOUS) for block in range(data.get("added_blocks", 0))}
        for record in data["records"]:
            core.check_record(record, samples, mib)
        listed = [(entry["terminal"], entry["block"]) for entry in data["records"] + data["problems"]]
        versions = {(record["terminal"], record["version"]) for record in data["records"]}
    except (KeyError, TypeError) as error:
        raise core.Failed(f"not a comparison file: {error}") from error
    if data.get("schema") != core.SCHEMA or not wanted or len(listed) != len(set(listed)) or set(listed) != wanted:
        raise core.Failed("the file does not hold each requested run exactly once")
    if len(versions) != len({name for name, _ in versions}):
        raise core.Failed("a terminal's version changed during the comparison")
    return dict(versions)


def figures(record):
    """The compared numbers of one record, and whether a smaller one is better."""
    result = {"Start to program running (ms)": (record["startup_ms"], True)}
    for percent in (50, 99):
        value = core.percentile(record["replies_ns"], percent) / 1e6
        result[f"Idle query reply, p{percent} (ms)"] = (value, True)
    for case in core.workload.CASES:
        entry = record["cases"][case]
        seconds = statistics.median(entry["writes_ns"]) / 1e9
        result[f"Output speed, {case} (MiB/s)"] = (entry["bytes"] / 1048576 / seconds, False)
    total_mib = core.workload.WRITES * sum(entry["bytes"] for entry in record["cases"].values()) / 1048576
    cpu_ms = 1000 * sum(entry["cpu_s"] for entry in record["cases"].values())
    result["CPU per MiB of output (ms)"] = (cpu_ms / total_mib, True)
    result["Idle CPU (%)"] = (record["idle_cpu_percent"], True)
    result["Memory after the run (MiB)"] = (record["end_footprint_bytes"] / 1048576, True)
    result["Lifetime peak memory (MiB)"] = (record["peak_footprint_bytes"] / 1048576, True)
    return result


def shared_blocks(data):
    """The blocks in which every terminal has a valid run: only there did they meet the same conditions. The
    added ones of both builds of SonicTerm are no part of the comparison with the others."""
    finished = {}
    for record in data["records"]:
        finished.setdefault(record["block"], set()).add(record["terminal"])
    return {block for block, names in finished.items() if block < data["blocks"] and names == set(data["terminals"])}


def report(args):
    data = json.loads(args.file.read_text())
    versions = check_document(data)
    shared = shared_blocks(data)
    # Only terminals with a valid run have columns; the others are named below the table.
    names = [name for name in data["terminals"] if name in versions]
    groups = {}
    for record in data["records"]:
        if record["block"] not in shared:
            continue
        for label, (value, smaller) in figures(record).items():
            groups.setdefault((label, smaller), {}).setdefault(record["terminal"], []).append(value)
    setup = data["setup"]
    ghostty = (f"; Ghostty, which counts bytes, for {core.GHOSTTY_HISTORY_BYTES}"
               if any(core.kind_of(name) == "Ghostty" for name in names) else "")
    if len(shared) == data["blocks"]:
        basis = "Median of all blocks, with the range."
    elif shared:
        basis = (f"Median of the {len(shared)} of {data['blocks']} blocks in which every terminal finished, "
                 "with the range.")
    else:
        basis = "No block has a valid run of every terminal, so there is nothing to compare."
    print(f"{data['machine']}, {data.get('os', 'macOS')} {data['system']}, {setup['grid'][0]}x{setup['grid'][1]} cells, "
          f"{setup['font']}, {setup['mib']} MiB per output case and half of that for "
          f"{', '.join(core.workload.HALVED)}, each sent {core.workload.WRITES} times in a row. Each terminal was asked for "
          f"{setup['history_rows']} history rows{ghostty}. "
          f"{basis}\n")
    if shared:
        print("| | " + " | ".join(f"{name} {versions[name]}" for name in names) + " |")
        print("|---" * (len(names) + 1) + "|")
    rows = {}
    for (label, smaller), values in groups.items():
        medians = {name: statistics.median(numbers) for name, numbers in values.items()}
        ranked = {name: median for name, median in medians.items() if name != core.PREVIOUS}
        best = (min if smaller else max)(ranked.values())
        rows[label] = ranked, [name for name in ranked if ranked[name] == best]
        cells = []
        for name in names:
            text = f"{medians[name]:.3g}"
            text = f"**{text}**" if name in rows[label][1] else text
            cells.append(f"{text} ({min(values[name]):.3g}–{max(values[name]):.3g})")
        print(f"| {label} | " + " | ".join(cells) + " |")
    if shared:
        rest = {name: [record["rest_cpu_percent"] for record in data["records"]
                       if record["terminal"] == name and record["block"] in shared] for name in names}
        print(f"\nIdle CPU covers {setup['idle_s']:g} s right after output, while a cursor may blink. Over the same time "
              f"from {max(setup['rest_after_s'], setup['idle_s']):g} s after output, which is not ranked: "
              + ", ".join(f"{name} {statistics.median(values):.3g}% ({min(values):.3g}–{max(values):.3g})"
                          for name, values in rest.items() if values) + ".")
    scripted = [f"{name} {versions[name]}" for name in names
                if core.kind_of(name) == "SonicTerm" and not core.takes_command(versions[name])]
    if scripted:
        print(f"\n{', '.join(scripted)} takes no command, so a shell script starts its program; "
              "its start time includes that.")
    if data.get("wezterm_front_end") and any(core.kind_of(name) == "WezTerm" for name in names):
        print(f"\nWezTerm drew with its {data['wezterm_front_end']} front end, not its default one.")
    counts = {name: sum(record["terminal"] == name and record["block"] < data["blocks"] for record in data["records"])
              for name in data["terminals"]}
    print(f"\nValid runs out of {data['blocks']}: "
          + ", ".join(f"{name} {count}" for name, count in counts.items())
          + f". Failed runs: {len(data['problems'])}.")
    for problem in data["problems"]:
        print(f"- {problem['terminal']}, block {problem['block']}: {problem['error']}")
    for name, reason in data.get("left_out", {}).items():
        print(f"- {name} was left out: {reason}")
    absent = [name for name, count in counts.items() if count == 0]
    if absent:
        raise core.Failed("no valid run of " + ", ".join(absent))
    if not shared:
        raise core.Failed("no block has a valid run of every terminal")
    if args.require_lead:
        core.release_rules().require(data, rows, shared, versions, args.require_lead)
