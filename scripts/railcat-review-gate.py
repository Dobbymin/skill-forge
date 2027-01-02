"""Fail closed unless this exact PR head has the required review evidence."""
import json
import re
import sys

RECORD = re.compile(
    r"<!-- sf-review sha=([0-9a-f]{40}) role=(cross|self) "
    r"family=(gpt|gemini|claude|local) model=([a-z0-9.-]+) "
    r"effort=([a-z0-9.-]+) verdict=(PASS|BLOCK) -->"
)


def gate(pr, head, branch, number, allow_merged_cleanup=False):
    if not re.fullmatch(r"[0-9a-f]{40}", head):
        raise ValueError("invalid local HEAD")
    if (pr.get("headRefOid") != head or pr.get("baseRefName") != "main"
            or pr.get("headRefName") != branch or pr.get("number") != number):
        raise ValueError("PR, branch, base or HEAD mismatch")
    if allow_merged_cleanup and pr.get("state") == "MERGED":
        return
    if pr.get("state") != "OPEN":
        raise ValueError("PR is not open")
    body = pr.get("body")
    if not isinstance(body, str):
        raise ValueError("missing review evidence")
    entries = []
    for line in body.splitlines():
        if not line.startswith("<!-- sf-review"):
            continue
        found = RECORD.fullmatch(line)
        if not found:
            raise ValueError("malformed review evidence")
        sha, role, family, model, effort, verdict = found.groups()
        if sha != head:
            continue
        if verdict != "PASS":
            raise ValueError("blocking current HEAD review")
        if role == "self":
            if (family, model, effort) != ("local", "self", "none"):
                raise ValueError("invalid self review evidence")
        elif family == "local" or not model.startswith(family + "-") or effort == "none":
            raise ValueError("invalid independent review evidence")
        entries.append((role, family))
    cross = [family for role, family in entries if role == "cross"]
    if len(cross) != 2 or len(set(cross)) != 2 or "gpt" not in cross:
        raise ValueError("need two independent model families including GPT")
    if entries.count(("self", "local")) != 1:
        raise ValueError("need exactly one self review")


if __name__ == "__main__":
    try:
        args = sys.argv[1:]
        if len(args) not in (3, 4) or (len(args) == 4 and args[3] != "--allow-merged-cleanup"):
            raise ValueError("usage: <HEAD> <branch> <PR> [--allow-merged-cleanup]")
        gate(json.load(sys.stdin), args[0], args[1], int(args[2]), len(args) == 4)
    except (ValueError, TypeError, AttributeError, IndexError) as error:
        print(f"review gate: {error}", file=sys.stderr)
        sys.exit(1)
    print("review gate: exact PR/HEAD; open-review evidence or merged cleanup")
