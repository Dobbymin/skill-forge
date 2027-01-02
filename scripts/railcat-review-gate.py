"""Fail closed unless this exact PR head has the required review evidence."""
import json
import re
import sys

RECORD = re.compile(
    r"<!-- sf-review sha=([0-9a-f]{40}) role=(cross|self) "
    r"family=(gpt|gemini|claude|local) model=([a-z0-9.-]+) "
    r"effort=([a-z0-9.-]+) verdict=(PASS|BLOCK) -->"
)


def gate(pr, head):
    if not re.fullmatch(r"[0-9a-f]{40}", head):
        raise ValueError("invalid local HEAD")
    if pr.get("headRefOid") != head or pr.get("baseRefName") != "main" or pr.get("state") != "OPEN":
        raise ValueError("PR state, base or HEAD mismatch")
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
        gate(json.load(sys.stdin), sys.argv[1])
    except (ValueError, TypeError, AttributeError, IndexError) as error:
        print(f"review gate: {error}", file=sys.stderr)
        sys.exit(1)
    print("review gate: exact HEAD, two model families and self review")
