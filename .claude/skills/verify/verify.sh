#!/usr/bin/env bash
# Bookkeeping for the verify skill: one verification at a time per clone, results bound to a commit.
#   begin                      take the lock (exit 75: another checkout is verifying)
#   start <name> <command>     run a process in the background, recorded so that it can be stopped
#   container <name>           record a container name before `docker run --name <name>`
#   renew                      extend the lease; do it before every check
#   end <통과|실패|미실행>      stop everything recorded, record the result, release the lock
#   skip <reason>              record 해당 없음 for HEAD
#   gate <commit>              exit 0 only when <commit> is recorded as 통과 or 해당 없음
# A lock whose lease ran out belongs to a dead session: the next `begin` stops its processes and takes over.
set -euo pipefail
lease=${RAILCAT_VERIFY_LEASE:-1200}
top=$(git rev-parse --show-toplevel)
state="$(cd "$(git rev-parse --git-common-dir)" && pwd)/railcat-verify"
lock="$state/lock"
mkdir -p "$state/results"

die() { echo "verify: $1" >&2; exit "${2:-1}"; }
now() { date +%s; }
born() { ps -o lstart= -p "$1" 2>/dev/null || true; }
clean() {
  local status
  status=$(git -C "$top" status --porcelain --untracked-files=all) || return 1
  [ -z "$status" ]
}
run_id=${RAILCAT_VERIFY_RUN_ID:-}
need_id() { [[ "$run_id" =~ ^[A-Za-z0-9-]{16,128}$ ]] || die "set a unique RAILCAT_VERIFY_RUN_ID for this verification"; }
mine() { [ "$(cat "$lock/owner" 2>/dev/null)" = "$top" ] && [ "$(cat "$lock/run-id" 2>/dev/null)" = "$run_id" ]; }

# short critical section around every change of the lock
mutex() {
  local i
  for i in $(seq 100); do
    if mkdir "$state/mutex" 2>/dev/null; then trap 'rmdir "$state/mutex" 2>/dev/null || true' EXIT; return; fi
    [ -z "$(find "$state/mutex" -maxdepth 0 -mmin +2 2>/dev/null)" ] || rmdir "$state/mutex" 2>/dev/null || true
    sleep 0.2
  done
  die "could not lock $state/mutex"
}

stop_all() {
  local pid start name i
  if [ -f "$lock/pids" ]; then
    while IFS='|' read -r pid start; do
      # the start time guards against a reused process id
      [ -n "$start" ] && [ "$(born "$pid")" = "$start" ] || continue
      kill -TERM -- "-$pid" 2>/dev/null || true
      for i in $(seq 25); do kill -0 -- "-$pid" 2>/dev/null || break; sleep 0.2; done
      kill -KILL -- "-$pid" 2>/dev/null || true
    done < "$lock/pids"
  fi
  if [ -f "$lock/containers" ]; then
    while read -r name; do docker rm -f "$name" >/dev/null 2>&1 || true; done < "$lock/containers"
  fi
}

need_mine() { need_id; mine || die "this checkout does not hold the lock (never taken, or the lease ran out): run begin again"; }

case ${1:-} in
  begin)
    need_id
    [[ "$lease" =~ ^[1-9][0-9]{0,4}$ ]] && [ "$lease" -le 86400 ] || die "invalid verification lease"
    clean || die "uncommitted or untracked files: commit, ignore or remove them first, or the app that runs is not the commit that gets merged"
    mutex
    mkdir -p "$state/used-run-ids"
    [ ! -e "$state/used-run-ids/$run_id" ] || die "verification run ID already used"
    if [ -d "$lock" ]; then
      old_lease=$(cat "$lock/lease") || die "verification lease metadata missing"
      renewed=$(cat "$lock/renewed") || die "verification renewal metadata missing"
      [[ "$old_lease" =~ ^[1-9][0-9]{0,4}$ ]] && [ "$old_lease" -le 86400 ] && [[ "$renewed" =~ ^[0-9]{1,12}$ ]] || die "invalid verification lock metadata"
      left=$(( renewed + old_lease - $(now) ))
      if [ "$left" -gt 0 ]; then die "busy: $(cat "$lock/owner"), lease ends in ${left}s unless renewed" 75; fi
      stop_all
      rm -rf "$lock"
    fi
    mkdir "$state/used-run-ids/$run_id"
    pending_lock=$(mktemp -d "$state/lock-new.XXXXXXXX")
    now > "$pending_lock/renewed"; git rev-parse HEAD > "$pending_lock/commit"; printf '%s\n' "$top" > "$pending_lock/owner"
    printf '%s\n' "$run_id" > "$pending_lock/run-id"
    printf '%s\n' "$lease" > "$pending_lock/lease"
    mv "$pending_lock" "$lock"
    echo "verify: started on $(cat "$lock/commit")" ;;
  start)
    [ $# -eq 3 ] || die "usage: start <name> <command>"
    mutex; need_mine; now > "$lock/renewed"
    log="$state/$2.log"
    set -m # own process group, so that child processes stop with it
    nohup bash -c "$3" > "$log" 2>&1 < /dev/null &
    pid=$!
    set +m
    echo "$pid|$(born "$pid")" >> "$lock/pids"
    echo "verify: $2 pid $pid, log $log" ;;
  container)
    [ $# -eq 2 ] || die "usage: container <name>"
    mutex; need_mine; now > "$lock/renewed"
    ! docker container inspect "$2" >/dev/null 2>&1 || die "container $2 already exists and is not from this run"
    echo "$2" >> "$lock/containers" ;;
  renew)
    mutex; need_mine; now > "$lock/renewed" ;;
  end)
    case ${2:-} in 통과|실패|미실행) ;; *) die "usage: end <통과|실패|미실행>";; esac
    mutex; need_mine
    commit=$(cat "$lock/commit"); result=$2; bad=
    stop_all
    [ "$(git rev-parse HEAD)" = "$commit" ] || bad="HEAD moved during the run"
    clean || bad="files changed during the run"
    if [ -n "$bad" ] && [ "$result" = 통과 ]; then result=미실행; fi
    printf '%s\n' "$result" > "$state/results/$commit"
    rm -rf "$lock"
    echo "verify: $commit $result"
    [ -z "$bad" ] || die "$bad: commit and verify again" ;;
  skip)
    [ -n "${2:-}" ] || die "usage: skip <reason>"
    clean || die "uncommitted or untracked files"
    [ "$(head -n 1 "$state/results/$(git rev-parse HEAD)" 2>/dev/null)" != 실패 ] || die "HEAD is recorded as 실패"
    printf '해당 없음\n%s\n' "$2" > "$state/results/$(git rev-parse HEAD)" ;;
  gate)
    [ -n "${2:-}" ] || die "usage: gate <commit>"
    clean || die "cannot verify a clean checkout"
    [ "$(git rev-parse HEAD)" = "$2" ] || die "checkout HEAD differs from the requested commit"
    result=$(head -n 1 "$state/results/$2" 2>/dev/null || true)
    case $result in 통과|"해당 없음") echo "verify: $2 $result";; *) die "$2 ${result:-미실행}";; esac ;;
  *) sed -n '2,11s/^# \{0,1\}//p' "$0" >&2; exit 2 ;;
esac
