#!/bin/sh
# Ship the current branch: full check → second-model review → push → pull
# request → merge into main → delete the branch (remote and local) and its
# worktree. One command instead of a dozen agent steps.
# Usage (from the branch's worktree, clean tree):
#   scripts/ship.sh [--title "type(scope): summary"] [--body-file FILE]
#                   [--no-merge] [--keep-worktree] [--dry-run]
#                   [--no-review REASON] [--main-red REASON] [--selected]
#                   [--allow-revert FILE] (repeatable; recorded in PR body)
#   --title          PR title (default: the branch's first commit subject)
#   --body-file      PR description (default: the branch's commit subjects)
#   --no-merge       stop after opening the PR (review first)
#   --keep-worktree  keep the worktree and the local branch after the merge
#   --dry-run        check the preconditions and print the plan; pushes,
#                    opens, merges and deletes nothing
#   --no-review      merge without the second-model review; REASON goes into
#                    the pull request (e.g. reviewer unavailable, docs only)
#   --main-red       merge although main's CI is not green, for a change that
#                    repairs it; REASON goes into the pull request
#   --selected       check with `check.sh --selected` instead of the full check.
#                    Being tried out (docs/DEVELOPMENT.md "Selected checks"); a
#                    note goes into the pull request
# Nothing is merged while the newest finished run on main, of ci.yml or of the
# night (nightly.yml), is not green (scripts/main_ci.py; cancelled is not green) or GitHub cannot be asked. The
# question is asked before the check and again right before every push of main.
# The worktree is never removed while the caller's working directory is inside
# it or the caller runs in an agent worktree (ORCA_WORKTREE_ID, set by Orca): an agent would
# lose its working directory and could not send its final report. It is then
# kept together with its local branch (checked out there), and the last line
# names the command that removes both later.
# The full `scripts/check.sh --brief` runs unless it already passed on this
# exact HEAD with a clean tree (stamp written by check.sh). Then
# scripts/review.sh must approve this exact HEAD (its stored verdict is reused);
# its summary and findings go into the pull request. A change to
# the preview hot paths or an export input (changed_scope.speed_files) also needs a pass of
# scripts/speed-gate.sh for this exact HEAD against v0.1.0-beta.4: it runs here on a host set up for it,
# elsewhere the merge is refused (--no-merge still opens the pull request, and
# the gate and the merge run on the measuring Mac). If main moved since the
# branch was checked, `check.sh --brief --quick` runs on the merge before it is
# pushed (separately green changes can break each other). If origin/main
# moves before the push, retry the merge and check, up to three attempts.
# Other failures stop the run.
# The last line of output always says the outcome: `ship: merged PR #N as
# <sha>; …`, `ship: opened PR #N …`, `ship: dry run …` (exit 0) or
# `ship: FAILED …` (exit ≠ 0).
set -eu

# The worktree (and this file) may be removed at the end: run from a copy.
if [ -z "${RAWTONIC_SHIP_COPY:-}" ]; then
  copy=$(mktemp "${TMPDIR:-/tmp}/rawtonic-ship.XXXXXX")
  cp "$0" "$copy"
  RAWTONIC_SHIP_COPY=$copy RAWTONIC_SHIP_CALLER=$(pwd -P) \
    RAWTONIC_SHIP_REPO=$(cd "$(dirname "$0")/.." && pwd -P) exec sh "$copy" "$@"
fi
STEP=start; DONE=0; LOCK_HELD=''; ATTEMPTS=0
finish() {
  status=$?
  rm -f "$RAWTONIC_SHIP_COPY"
  [ -z "$LOCK_HELD" ] || rmdir "$LOCK_HELD" 2>/dev/null || true
  if [ "$DONE" = 0 ]; then
    [ "$status" != 0 ] || status=1
    printf 'ship: FAILED during %s (exit %s); merge attempts: %s\n' "$STEP" "$status" "$ATTEMPTS" >&2
  fi
  exit "$status"
}
trap finish EXIT
cd "$RAWTONIC_SHIP_REPO"

TITLE=''; BODY_FILE=''; MERGE=1; KEEP=0; DRY=0; NO_REVIEW=''; ALLOW_REVERTS=''; MAIN_RED=''; SELECTED=0
while [ $# -gt 0 ]; do
  case "$1" in
    --title) TITLE=$2; shift 2 ;;
    --body-file) BODY_FILE=$2; shift 2 ;;
    --no-merge) MERGE=0; shift ;;
    --keep-worktree) KEEP=1; shift ;;
    --dry-run) DRY=1; shift ;;
    --selected) SELECTED=1; shift ;;
    --no-review) NO_REVIEW=$2; shift 2 ;;
    --main-red)
      # A forgotten reason must not swallow the next option (--dry-run).
      case "${2:-}" in ''|--*) echo 'ship: --main-red needs the reason' >&2; exit 2 ;; esac
      MAIN_RED=$2; shift 2 ;;
    --allow-revert)
      case "$2" in
        *'
'*) echo 'ship: --allow-revert paths must not contain newlines' >&2; exit 2 ;;
      esac
      ALLOW_REVERTS="${ALLOW_REVERTS}${2}
"
      shift 2 ;;
    *) echo "ship: unknown option: $1" >&2; exit 2 ;;
  esac
done

say() { printf '== %s\n' "$*"; }
warn() { printf 'ship: warning: %s\n' "$*" >&2; }
die() { printf 'ship: %s\n' "$*" >&2; exit 1; }
# The outcome line; marks the run as finished for the EXIT trap.
result() { DONE=1; printf 'ship: %s\n' "$*"; }
check_reverts() {
  set --
  while IFS= read -r path; do
    [ -z "$path" ] || set -- "$@" --allow-revert "$path"
  done <<EOF
$ALLOW_REVERTS
EOF
  python3 scripts/check_ship_reverts.py "$@"
}

# Fails, saying why, unless main's CI is green or the change is said to repair it.
check_main_ci() {
  ci_status=0
  ci_line=$(python3 scripts/main_ci.py) || ci_status=$?
  case "$ci_status" in
    0) say "$ci_line" ;;
    1)
      if [ -z "$MAIN_RED" ]; then
        warn "main's CI is not green: $ci_line. Wait for a green run, or repair main first; only the repair ships with --main-red REASON"
        return 1
      fi
      warn "main's CI is not green: $ci_line; merging as its repair: $MAIN_RED" ;;
    *) warn "$ci_line; nothing is merged without it"; return 1 ;;
  esac
}

STEP=preconditions
BRANCH=$(git symbolic-ref --short HEAD) || die "detached HEAD"
[ "$BRANCH" != main ] || die "on main; ship a feature branch"
[ -z "$(git status --porcelain)" ] || die "uncommitted changes; commit them first"
git fetch -q origin
# Branches may legitimately lag main; the guard scans their three-dot diff.
check_reverts
[ -n "$(git log --oneline origin/main..HEAD)" ] || die "no commits ahead of origin/main"
WORKTREE=$(pwd -P)
MAIN_DIR=$(git worktree list --porcelain | awk '/^worktree /{w=substr($0,10)} /^branch refs\/heads\/main$/{print w; exit}')
[ -n "$MAIN_DIR" ] || die "no worktree has main checked out"
# A pull request alone (--no-merge) may be opened while main is red.
[ "$MERGE" = 0 ] || check_main_ci || die "not merging into main"

# Why the worktree stays after the merge (empty: it is removed).
KEEP_WHY=''
case "$RAWTONIC_SHIP_CALLER/" in
  "$WORKTREE"/*) KEEP_WHY="the caller's working directory is inside it" ;;
esac
[ -z "${ORCA_WORKTREE_ID:-}" ] || KEEP_WHY="running in an agent worktree"
[ "$KEEP" = 0 ] || KEEP_WHY="--keep-worktree"
REMOVE_CMD="git -C '$MAIN_DIR' worktree remove '$WORKTREE' && git -C '$MAIN_DIR' branch -d '$BRANCH'"

# The speed gate (user decision 2026-12-22): asked before the long steps, so a
# host that cannot measure says so at once.
STEP="speed gate"
HEAD_SHA=$(git rev-parse HEAD)
SPEED=needed; SPEED_NOTE=''
if SPEED_WHY=$(scripts/speed-gate.sh --needed); then :; elif [ $? = 3 ]; then SPEED=''; fi
say "$SPEED_WHY"
if [ -n "$SPEED" ] && SPEED_NOTE=$(scripts/speed-gate.sh --passed "$HEAD_SHA"); then
  SPEED=passed
  say "speed gate: $SPEED_NOTE"
elif [ -n "$SPEED" ] && [ "$MERGE" = 1 ]; then
  say "speed gate: $SPEED_NOTE"
  SPEED_WHY=$(scripts/speed-gate.sh --can-run) ||
    die "not merged: $SPEED_WHY; ship with --no-merge here, then run scripts/speed-gate.sh and ship.sh on the measuring Mac"
fi

STEP=check
passed() { # stamp name (check-passed: the full check, check-selected)
  stamp="$(git rev-parse --git-dir)/rawtonic-$1"
  [ -f "$stamp" ] && [ "$(cat "$stamp")" = "$HEAD_SHA" ]
}
CHECK='scripts/check.sh --brief'
[ "$SELECTED" = 0 ] || CHECK="$CHECK --selected"
if passed check-passed; then
  SELECTED=0
  say "check: already passed on $HEAD_SHA"
elif [ "$SELECTED" = 1 ] && passed check-selected; then
  say "check: selected checks already passed on $HEAD_SHA"
elif [ "$DRY" = 1 ]; then
  say "check: would run $CHECK (no pass recorded for $HEAD_SHA)"
else
  say "check"
  $CHECK
fi

STEP=review
VERDICT_FILE="$(git rev-parse --git-dir)/rawtonic-review/$HEAD_SHA.json"
approved() { [ -f "$VERDICT_FILE" ] && grep -q '"verdict": *"approve"' "$VERDICT_FILE"; }
if [ -n "$NO_REVIEW" ]; then
  warn "no second-model review: $NO_REVIEW"
elif approved; then
  say "review: already approved on $HEAD_SHA"
elif [ "$DRY" = 1 ]; then
  say "review: would run scripts/review.sh (no approval recorded for $HEAD_SHA)"
else
  say "review"
  scripts/review.sh || die "review did not approve $HEAD_SHA; fix the findings, commit and ship again (verdict: $VERDICT_FILE)"
fi

if [ "$SPEED" = needed ] && [ "$MERGE" = 1 ]; then
  STEP="speed gate"
  if [ "$DRY" = 1 ]; then
    say "speed gate: would run scripts/speed-gate.sh"
  else
    say "speed gate"
    scripts/speed-gate.sh --candidate "$HEAD_SHA" ||
      die "the speed gate did not pass; over a limit only with the user's yes, value by value (scripts/speed-gate/accepted.tsv)"
    SPEED_NOTE=$(scripts/speed-gate.sh --passed "$HEAD_SHA") || die "no speed gate pass was recorded"
    SPEED=passed
  fi
fi

[ -n "$TITLE" ] || TITLE=$(git log --reverse --format=%s origin/main..HEAD | head -n 1)
if [ "$DRY" = 1 ]; then
  say "would push $BRANCH and open or reuse a pull request: $TITLE"
  if [ "$MERGE" = 0 ]; then
    result "dry run OK; would stop after the pull request (--no-merge)"
  elif [ -n "$KEEP_WHY" ]; then
    result "dry run OK; would merge $BRANCH into main ($MAIN_DIR) and keep the worktree at $WORKTREE ($KEEP_WHY)"
  else
    result "dry run OK; would merge $BRANCH into main ($MAIN_DIR) and remove the worktree at $WORKTREE"
  fi
  exit 0
fi

# Push and merge exactly the commit that was checked and reviewed.
[ "$(git rev-parse HEAD)" = "$HEAD_SHA" ] || die "HEAD moved during the check or review; ship again"

STEP=push
say "push $BRANCH"
git push -q -u origin "$HEAD_SHA:refs/heads/$BRANCH"

STEP="pull request"
NOTE=$(mktemp "${TMPDIR:-/tmp}/rawtonic-review-note.XXXXXX")
if [ -n "$NO_REVIEW" ]; then
  printf '## Second-model review\n\nSkipped for %s: %s\n' "$HEAD_SHA" "$NO_REVIEW" >"$NOTE"
else
  # shellcheck disable=SC2016  # Python source
  python3 -c '
import json, sys
v = json.load(open(sys.argv[1]))
by = " by %s" % v["reviewer"] if v.get("reviewer") else ""
by += " (author: %s)" % v["author"] if v.get("author") else ""
print("## Second-model review\n\nVerdict on %s%s: **%s**. %s" % (sys.argv[2], by, v["verdict"], v["summary"]))
for f in v["findings"]:
    print("- [%s] `%s:%s` %s" % (f["severity"], f["file"], f["line"], f["issue"]))
' "$VERDICT_FILE" "$HEAD_SHA" >"$NOTE"
fi
case "$SPEED" in
  passed) printf '\n## Speed gate\n\nOn %s: %s\n' "$HEAD_SHA" "$SPEED_NOTE" >>"$NOTE" ;;
  needed) printf '\n## Speed gate\n\nNot measured on %s; needed before the merge.\n' "$HEAD_SHA" >>"$NOTE" ;;
esac
# Keep intentional revert exceptions in the PR body, including reused PRs.
if [ -n "$ALLOW_REVERTS" ]; then
  printf '\n## Intentional reverts\n\nExplicit --allow-revert exceptions:\n%s' "$ALLOW_REVERTS" >>"$NOTE"
fi
if [ "$SELECTED" = 1 ]; then
  printf '\n## Checks\n\nSelected checks only (check.sh --selected), not the full check.\n' >>"$NOTE"
fi
if [ -n "$MAIN_RED" ]; then
  printf '\n## Merged on a red main\n\nRepair of main (--main-red): %s\n' "$MAIN_RED" >>"$NOTE"
fi
# Only an open pull request counts: `gh pr view BRANCH` also returns a merged
# or closed one, and a branch name shipped again would then get its review note
# on the old pull request and be merged under that number.
PR_URL=$(gh pr view "$BRANCH" --repo rawtonic-app/rawtonic --json url,state \
  --jq 'select(.state == "OPEN") | .url' 2>/dev/null) || PR_URL=''
if [ -n "$PR_URL" ]; then
  say "pull request exists: $PR_URL"
  if [ -n "$ALLOW_REVERTS" ]; then
    EXISTING_BODY=$(mktemp "${TMPDIR:-/tmp}/rawtonic-pr-existing.XXXXXX")
    gh pr view "$PR_URL" --json body --jq .body >"$EXISTING_BODY"
    printf '\n## Intentional reverts\n\nExplicit --allow-revert exceptions:\n%s' "$ALLOW_REVERTS" >>"$EXISTING_BODY"
    gh pr edit "$PR_URL" --body-file "$EXISTING_BODY"
    rm -f "$EXISTING_BODY"
  fi
  gh pr comment "$PR_URL" --body-file "$NOTE" >/dev/null || die "review note not added to $PR_URL; nothing merged"
else
  BODY=$(mktemp "${TMPDIR:-/tmp}/rawtonic-pr.XXXXXX")
  if [ -n "$BODY_FILE" ]; then cat "$BODY_FILE" >"$BODY"; else git log --reverse --format='- %s' origin/main..HEAD >"$BODY"; fi
  { printf '\n'; cat "$NOTE"; } >>"$BODY"
  PR_URL=$(gh pr create --repo rawtonic-app/rawtonic --base main --head "$BRANCH" --title "$TITLE" --body-file "$BODY")
  rm -f "$BODY"
  say "pull request: $PR_URL"
fi
rm -f "$NOTE"
PR_NUM=${PR_URL##*/}
if [ "$MERGE" = 0 ]; then
  result "opened PR #$PR_NUM ($PR_URL); not merged (--no-merge)"
  exit 0
fi

STEP=merge
say "merge into main ($MAIN_DIR)"
# Ships from the worktrees of one clone share its main checkout: one at a time.
LOCK="$(cd "$(git rev-parse --git-common-dir)" && pwd -P)/rawtonic-ship.lock"
mkdir "$LOCK" 2>/dev/null ||
  die "another ship.sh is merging in this clone; ship again when it is done (if none runs, remove $LOCK)"
LOCK_HELD=$LOCK
[ "$(git -C "$MAIN_DIR" symbolic-ref -q --short HEAD)" = main ] || die "$MAIN_DIR is no longer on main"
[ -z "$(git -C "$MAIN_DIR" status --porcelain --untracked-files=no)" ] || die "main checkout has uncommitted changes; merge by hand"
SUMMARY=$(printf '%s' "$TITLE" | sed 's/^[a-z]*\(([^)]*)\)\{0,1\}!\{0,1\}: //')
while :; do
  STEP=merge
  git -C "$MAIN_DIR" pull -q --ff-only origin main
  # A local main ahead of origin/main would push unchecked commits along.
  MAIN_BEFORE=$(git -C "$MAIN_DIR" rev-parse HEAD)
  [ "$MAIN_BEFORE" = "$(git -C "$MAIN_DIR" rev-parse origin/main)" ] ||
    die "main in $MAIN_DIR has commits that are not on origin/main; push or drop them, then ship again"
  check_reverts
  ATTEMPTS=$((ATTEMPTS + 1))
  if ! git -C "$MAIN_DIR" merge -q --no-ff "$HEAD_SHA" -m "Merge pull request #$PR_NUM: $SUMMARY"; then
    git -C "$MAIN_DIR" merge --abort
    die "merge conflict with main; rebase $BRANCH onto origin/main and ship again"
  fi
  # Main moved since the branch was checked: changes that pass on their own can
  # still break each other (#455/#456), so check the merged tree before pushing.
  if ! git merge-base --is-ancestor "$MAIN_BEFORE" "$HEAD_SHA"; then
    STEP="check of the merge with main"
    say "main moved since the branch was checked: scripts/check.sh --brief --quick on the merge"
    if ! (cd "$MAIN_DIR" && scripts/check.sh --brief --quick); then
      git -C "$MAIN_DIR" reset -q --keep "$MAIN_BEFORE" || warn "local merge not undone: git -C '$MAIN_DIR' reset --keep $MAIN_BEFORE"
      die "the merge with current main fails the check; rebase $BRANCH onto origin/main, fix and ship again"
    fi
  fi
  # The check, the review and a retry take long: main can have turned red.
  STEP="CI state of main"
  if ! check_main_ci; then
    git -C "$MAIN_DIR" reset -q --keep "$MAIN_BEFORE" || warn "local merge not undone: git -C '$MAIN_DIR' reset --keep $MAIN_BEFORE"
    die "not merging into main; the local merge was undone"
  fi
  STEP="push main"
  if PUSH_STATUS=$(LC_ALL=C git -C "$MAIN_DIR" push --porcelain origin main); then
    break
  fi
  printf '%s\n' "$PUSH_STATUS" >&2
  # Leave main as it was, so the next ship does not push this merge along.
  git -C "$MAIN_DIR" reset -q --keep "$MAIN_BEFORE" ||
    die "push of main failed; local merge not undone: git -C '$MAIN_DIR' reset --keep $MAIN_BEFORE"
  # Git reports an unseen remote tip as "fetch first", or a known divergent
  # tip as "non-fast-forward". Remote hook rejections have a different status.
  if printf '%s\n' "$PUSH_STATUS" |
    awk -F '\t' '$1 == "!" && $2 == "refs/heads/main:refs/heads/main" &&
      ($3 == "[rejected] (fetch first)" || $3 == "[rejected] (non-fast-forward)") { retry = 1 }
      END { exit !retry }'
  then
    [ "$ATTEMPTS" -lt 3 ] ||
      die "origin/main kept moving; gave up after 3 merge attempts; the local merge was undone; ship again"
    say "origin/main moved; retrying after merge attempt $ATTEMPTS"
  else
    die "push of main failed; the local merge was undone; ship again"
  fi
done
MERGED=$(git -C "$MAIN_DIR" rev-parse --short HEAD)
MERGED_RESULT="merged PR #$PR_NUM as $MERGED ($PR_URL); merge attempts: $ATTEMPTS"

# Merged and pushed: from here on a failed clean-up step only warns.
STEP="clean up"
say "clean up"
cd "$MAIN_DIR"
git push -q origin --delete "$BRANCH" || warn "remote branch not deleted; run: git push origin --delete $BRANCH"
if [ -n "$KEEP_WHY" ]; then
  # The local branch stays: it is checked out in the kept worktree.
  result "$MERGED_RESULT; worktree kept at $WORKTREE ($KEEP_WHY); remove it later with: $REMOVE_CMD"
elif git worktree remove "$WORKTREE" && git branch -d "$BRANCH"; then
  result "$MERGED_RESULT; worktree and branch removed"
else
  warn "worktree or local branch not removed"
  result "$MERGED_RESULT; clean up by hand: $REMOVE_CMD"
fi
