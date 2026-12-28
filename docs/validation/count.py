"""Counts the validation results from the CSV files next to this script.

usage: python3 docs/validation/count.py
"""
import collections
import csv
import math
import pathlib

HERE = pathlib.Path(__file__).parent
BLIND = ("8", "9", "10", "11")


def rows(name):
    with open(HERE / name, newline="", encoding="utf-8") as file:
        return list(csv.DictReader(file))


def rate(part, whole):
    """The rate with its 95% Wilson interval."""
    if not whole:
        return "none"
    p, z = part / whole, 1.96
    middle = p + z * z / (2 * whole)
    spread = z * math.sqrt(p * (1 - p) / whole + z * z / (4 * whole * whole))
    low, high = ((middle + side * spread) / (1 + z * z / whole) for side in (-1, 1))
    return f"{p:.1%} ({part} of {whole}; {low:.1%}-{high:.1%})"


keys, findings = rows("keys.csv"), rows("findings.csv")


def right(finding):
    """An unsure verdict counts as not right."""
    return finding["verdict"].startswith("right")


for name, rounds in [(f"Round {r}", (r,)) for r in BLIND] + [("Rounds 8 to 10, OCA", BLIND[:3]), ("Rounds 8 to 11", BLIND)]:
    wanted = [k for k in keys if k["round"] in rounds and not k["kind"].startswith("deprecated")]
    caught = sum(k["result"] == "caught" for k in wanted)
    # The manifest version is a key of every module, and never missed.
    harder = [k for k in wanted if k["expected_code"] != "PTX-M002"]
    covered = sum(k["result"] != "missed (not covered)" for k in wanted)
    judged = [f for f in findings if f["round"] in rounds]
    strong = [f for f in judged if f["severity"] != "info"]
    print(name)
    print("  recall                       ", rate(caught, len(wanted)))
    print("  recall, covered only         ", rate(caught, covered))
    print("  recall, without PTX-M002     ", rate(sum(k["result"] == "caught" for k in harder), len(harder)))
    print("  precision, errors, warnings  ", rate(sum(map(right, strong)), len(strong)))
    print("  precision, all               ", rate(sum(map(right, judged)), len(judged)))

print("\n| Code | Blind rounds 8 to 11 | Rounds 1 to 7 |\n| --- | --- | --- |")
table = collections.defaultdict(lambda: [[0, 0], [0, 0]])
for finding in findings:
    cell = table[finding["code"]][finding["round"] not in BLIND]
    cell[0] += right(finding)
    cell[1] += 1
for code, cells in sorted(table.items()):
    print(f"| {code} |", " | ".join(f"{a} of {b}" if b else "-" for a, b in cells), "|")
