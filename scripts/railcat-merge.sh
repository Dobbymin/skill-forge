#!/usr/bin/env bash
# Skill Forge-specific evidence gate; the upstream Railcat merge command still owns the merge.
set -euo pipefail
[ "$#" -eq 1 ] || { echo "usage: RAILCAT_GITHUB_DIR=<current railcat-github skill> bash scripts/railcat-merge.sh <PR>" >&2; exit 2; }
cd "$(git rev-parse --show-toplevel)"
: "${RAILCAT_GITHUB_DIR:?set the current Railcat GitHub skill directory}"
head=$(git rev-parse HEAD)
gh pr view "$1" --json headRefOid,baseRefName,state,body | python3 -B scripts/railcat-review-gate.py "$head"
exec bash "$RAILCAT_GITHUB_DIR/scripts/pr.sh" merge "$1" lint typecheck test blood
