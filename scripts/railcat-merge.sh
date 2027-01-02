#!/usr/bin/env bash
# Skill Forge-specific evidence checks before and immediately before upstream Railcat's merge.
set -euo pipefail
[ "$#" -eq 1 ] || { echo "usage: RAILCAT_GITHUB_DIR=<current railcat-github skill> bash scripts/railcat-merge.sh <PR>" >&2; exit 2; }
cd "$(git rev-parse --show-toplevel)"
: "${RAILCAT_GITHUB_DIR:?set the current Railcat GitHub skill directory}"
SF_REVIEW_HEAD=$(git rev-parse HEAD)
export SF_REVIEW_HEAD
SF_REVIEW_BRANCH=$(git symbolic-ref --quiet --short HEAD)
export SF_REVIEW_BRANCH
export SF_REVIEW_PR=$1
export SF_REVIEW_GATE="$PWD/scripts/railcat-review-gate.py"
SF_REAL_GH=$(command -v gh)
export SF_REAL_GH
"$SF_REAL_GH" pr view "$SF_REVIEW_PR" --json number,headRefName,headRefOid,baseRefName,state,body | python3 -B "$SF_REVIEW_GATE" "$SF_REVIEW_HEAD" "$SF_REVIEW_BRANCH" "$SF_REVIEW_PR" --allow-merged-cleanup
# Fail closed if a Railcat upgrade changes the actual merge invocation.
pr_script="$RAILCAT_GITHUB_DIR/scripts/pr.sh"
grep -Fq 'gh pr merge "$pr" --squash --match-head-commit "$head"' "$pr_script" || {
  echo "review gate: Railcat merge invocation changed; revalidate the integration" >&2
  exit 1
}
shim=$(mktemp -d "${TMPDIR:-/tmp}/sf-gh.XXXXXXXX")
trap 'rm -rf -- "$shim"' EXIT
cat > "$shim/gh" <<'SHIM'
#!/usr/bin/env bash
set -euo pipefail
if [ "${1:-}" = pr ] && [ "${2:-}" = merge ]; then
  # Re-read evidence at the exact actual merge call, after Railcat waited for CI and rechecked comments.
  [ "$#" -eq 6 ] && [ "$3" = "$SF_REVIEW_PR" ] && [ "$4" = --squash ] &&
    [ "$5" = --match-head-commit ] && [ "$6" = "$SF_REVIEW_HEAD" ] || {
    echo "review gate: unexpected merge invocation" >&2
    exit 1
  }
  "$SF_REAL_GH" pr view "$SF_REVIEW_PR" --json number,headRefName,headRefOid,baseRefName,state,body |
    python3 -B "$SF_REVIEW_GATE" "$SF_REVIEW_HEAD" "$SF_REVIEW_BRANCH" "$SF_REVIEW_PR"
fi
exec "$SF_REAL_GH" "$@"
SHIM
chmod 700 "$shim/gh"
PATH="$shim:$PATH" bash "$pr_script" merge "$SF_REVIEW_PR" lint typecheck test blood
