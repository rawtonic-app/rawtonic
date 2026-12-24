#!/bin/sh
# Tests scripts/ship.sh against a throwaway repository: a local bare "origin",
# a main checkout and branch worktrees, with `gh` replaced by a stub. Nothing
# reaches GitHub. Run by scripts/check.sh; usage: scripts/ship_test.sh
set -eu
SHIP=$(cd "$(dirname "$0")" && pwd -P)/ship.sh
T=$(mktemp -d "${TMPDIR:-/tmp}/rawtonic-ship-test.XXXXXX")
T=$(cd "$T" && pwd -P)
trap 'rm -rf "$T"' EXIT
# Isolated from the user's git configuration (hooks, signing, hooksPath).
export GIT_CONFIG_GLOBAL="$T/gitconfig" GIT_CONFIG_NOSYSTEM=1 TMPDIR="$T"
# A ship.sh that runs check.sh (and so this test) passes its own state on;
# with it the test's ship.sh would work in the calling repository and run
# check.sh there again, recursing.
unset ORCA_WORKTREE_ID RAWTONIC_SHIP_COPY RAWTONIC_SHIP_CALLER RAWTONIC_SHIP_REPO
git config --global user.name Test
git config --global user.email test@example.org
git config --global init.defaultBranch main

mkdir "$T/bin"
cat >"$T/bin/gh" <<'EOF'
#!/bin/sh
# gh stub: no pull request exists until `gh pr create`. `pr view` prints what
# ship.sh's --jq selects: the URL of an open pull request ($GH_STATE.state
# holds another state, as for a merged one), else nothing.
case "$1 $2" in
  "pr view")
    [ -f "$GH_STATE" ] || exit 1
    [ "$(cat "$GH_STATE.state" 2>/dev/null || echo OPEN)" != OPEN ] || cat "$GH_STATE" ;;
  "pr comment") while [ $# -gt 0 ]; do [ "$1" = --body-file ] && cp "$2" "$GH_STATE.comment"; shift; done ;;
  "pr create")
    while [ $# -gt 0 ]; do [ "$1" = --body-file ] && cp "$2" "$GH_STATE.body"; shift; done
    echo https://github.com/rawtonic-app/rawtonic/pull/7 | tee "$GH_STATE" ;;
  "api "*)
    [ ! -f "$GH_STATE.offline" ] || { echo "error connecting to api.github.com" >&2; exit 1; }
    if [ "$2" = graphql ]; then  # the macOS check's status (scripts/macos_ci.sh)
      printf '{"data": {"repository": {"object": {"history": {"pageInfo": {"hasNextPage": false}, "nodes": [{"oid": "abc", "status": {"context": {"state": "%s", "createdAt": "%s", "creator": {"login": "nielsfranke"}}}}]}}}}}\n' \
        "$(cat "$GH_STATE.mac" 2>/dev/null || echo SUCCESS)" "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
      exit 0
    fi
    case "$2" in */nightly.yml/*) state=night ;; *) state=ci ;; esac
    printf '{"workflow_runs": [{"run_number": 1, "status": "completed", "conclusion": "%s", "head_sha": "abc", "html_url": "run-url", "created_at": "%s"}]}\n' \
      "$(cat "$GH_STATE.$state" 2>/dev/null || echo success)" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" ;;
  *) echo "gh stub: unexpected: $*" >&2; exit 1 ;;
esac
EOF
chmod +x "$T/bin/gh"
export PATH="$T/bin:$PATH"

FAILS=0
fail() { printf 'FAIL: %s\n' "$*"; FAILS=$((FAILS + 1)); }
expect_last() { # file pattern
  last=$(tail -n 1 "$1")
  # shellcheck disable=SC2254  # $2 is a glob on purpose
  case "$last" in
    $2) ;;
    *) fail "last line '$last' does not match '$2'" ;;
  esac
}

git init -q --bare "$T/origin.git"
git clone -q "$T/origin.git" "$T/main" 2>/dev/null
mkdir "$T/main/scripts"
cp "$SHIP" "$T/main/scripts/ship.sh"
cp "$(dirname "$SHIP")/check_ship_reverts.py" "$T/main/scripts/check_ship_reverts.py"
cp "$(dirname "$SHIP")/main_ci.py" "$T/main/scripts/main_ci.py"
cp "$(dirname "$SHIP")/review.sh" "$T/main/scripts/review.sh"
cp -R "$(dirname "$SHIP")/review" "$T/main/scripts/review"
# Speed gate stub: branches named speed* need it; $SPEED_HOST = can this host
# run it, $SPEED_RUN = the exit code of a run (0 records a pass).
cat >"$T/main/scripts/speed-gate.sh" <<'EOF'
#!/bin/sh
stamp="$(git rev-parse --git-dir)/speed-stub"
case "$1" in
  --needed)
    case "$(git symbolic-ref --short HEAD)" in
      speedbroken*) echo "stub error"; exit 1 ;;
      speed*) echo "stub needed" ;;
      *) echo "stub not needed"; exit 3 ;;
    esac ;;
  --passed) [ "$(cat "$stamp" 2>/dev/null)" = "$2" ] && echo "stub pass" ;;
  --can-run) [ "${SPEED_HOST:-no}" = yes ] || { echo "stub: no measuring Mac"; exit 1; } ;;
  --candidate) [ "${SPEED_RUN:-0}" = 0 ] || exit "$SPEED_RUN"; echo "$2" >"$stamp" ;;
esac
EOF
chmod +x "$T/main/scripts/speed-gate.sh"
git -C "$T/main" add scripts
git -C "$T/main" commit -q -m "chore: start"
git -C "$T/main" push -q origin main

# Reviewer stubs for scripts/review.sh (RAWTONIC_REVIEWER).
for v in approve changes_requested; do
  # shellcheck disable=SC2016  # the stub's own $1
  printf '#!/bin/sh\ncat >/dev/null\nprintf %s >"$1"\n' \
    "'{\"verdict\": \"$v\", \"summary\": \"stub $v\", \"findings\": []}'" >"$T/bin/review-$v"
  chmod +x "$T/bin/review-$v"
done

# new_branch NAME: a worktree with one commit and a recorded check pass and,
# unless NAME starts with "unreviewed", an approving review.
new_branch() {
  git -C "$T/main" worktree add -q -b "$1" "$T/wt-$1" main
  echo "$1" >"$T/wt-$1/$1.txt"
  git -C "$T/wt-$1" add "$1.txt"
  git -C "$T/wt-$1" commit -q -m "feat: $1"
  gd=$(git -C "$T/wt-$1" rev-parse --git-dir); head=$(git -C "$T/wt-$1" rev-parse HEAD)
  echo "$head" >"$gd/rawtonic-check-passed"
  case "$1" in
    unreviewed*) ;;
    *) mkdir -p "$gd/rawtonic-review"
       echo '{"verdict": "approve", "summary": "ok", "findings": []}' >"$gd/rawtonic-review/$head.json" ;;
  esac
  rm -f "$T/gh-$1" "$T/gh-$1.body" "$T/gh-$1.comment" "$T/gh-$1.state"
}
ship() { # name dir args... (runs ship.sh of worktree NAME from DIR)
  name=$1 dir=$2; shift 2
  (cd "$dir" && GH_STATE="$T/gh-$name" sh "$T/wt-$name/scripts/ship.sh" "$@") >"$T/out" 2>&1
}

# 1. --dry-run pushes nothing.
new_branch dry
ship dry "$T/wt-dry" --dry-run || fail "dry run exited $?"
expect_last "$T/out" "ship: dry run OK; would merge dry into main * and keep the worktree at $T/wt-dry *"
git -C "$T/origin.git" rev-parse -q --verify refs/heads/dry >/dev/null && fail "dry run pushed the branch"

# 2. A dirty tree fails with a FAILED line and exit 1.
echo x >"$T/wt-dry/dirty.txt"
if ship dry "$T/wt-dry"; then fail "dirty tree shipped"; fi
expect_last "$T/out" "ship: FAILED during preconditions (exit 1); merge attempts: 0"
grep -q "uncommitted changes" "$T/out" || fail "dirty tree: no reason given"

# 3. --no-merge opens the PR and leaves main alone.
new_branch review
ship review "$T/wt-review" --no-merge --allow-revert 'photo settings' || fail "--no-merge exited $?"
grep -q 'photo settings' "$T/gh-review.body" || fail "allow-revert missing from PR body"
expect_last "$T/out" "ship: opened PR #7 (https://github.com/rawtonic-app/rawtonic/pull/7); not merged (--no-merge)"
git -C "$T/origin.git" rev-parse -q --verify refs/heads/review >/dev/null || fail "--no-merge did not push the branch"
[ "$(git -C "$T/origin.git" log --oneline main | wc -l)" -eq 1 ] || fail "--no-merge changed main"

# 4. Shipping from inside the worktree merges and keeps the worktree and branch.
new_branch inside
ship inside "$T/wt-inside/scripts" --title "feat(x): inside" || fail "ship from inside exited $?"
expect_last "$T/out" "ship: merged PR #7 as * worktree kept at $T/wt-inside (the caller's working directory is inside it); remove it later with: *"
[ -d "$T/wt-inside" ] || fail "worktree the caller was in was removed"
git -C "$T/main" rev-parse -q --verify refs/heads/inside >/dev/null || fail "checked-out local branch was deleted"
git -C "$T/origin.git" rev-parse -q --verify refs/heads/inside >/dev/null && fail "remote branch not deleted"
[ "$(git -C "$T/origin.git" log -1 --format=%s main)" = "Merge pull request #7: inside" ] || fail "origin/main lacks the merge"
cmd=$(tail -n 1 "$T/out" | sed 's/.*remove it later with: //')
sh -c "$cmd" >/dev/null 2>&1 || fail "printed removal command failed: $cmd"
[ -d "$T/wt-inside" ] && fail "printed removal command left the worktree"

# 4b. Slider or GPU code: refused where the speed gate cannot run (also when
# the path filter itself fails), --no-merge still opens the pull request.
for b in speed1 speedbroken; do
  new_branch "$b"
  ship "$b" "$T/main" && fail "$b merged without the speed gate"
  expect_last "$T/out" "ship: FAILED during speed gate (exit 1)*"
  grep -q "not merged: stub: no measuring Mac" "$T/out" || fail "$b: no reason given"
  git -C "$T/origin.git" rev-parse -q --verify "refs/heads/$b" >/dev/null && fail "$b was pushed"
done
ship speed1 "$T/main" --no-merge || fail "--no-merge without the speed gate exited $?"
grep -q "Not measured on" "$T/gh-speed1.body" || fail "missing speed gate not named in the pull request"
# On a measuring host a failing run stops the merge, a passing one goes into the pull request.
# shellcheck disable=SC2030  # meant for this run only
(export SPEED_HOST=yes SPEED_RUN=1; ship speed1 "$T/main") && fail "merged after a failed speed gate"
expect_last "$T/out" "ship: FAILED during speed gate (exit 1)*"
# shellcheck disable=SC2031  # as above
(export SPEED_HOST=yes; ship speed1 "$T/main") || fail "ship after a passed speed gate exited $?"
expect_last "$T/out" "ship: merged PR #7 as *"
grep -q "stub pass" "$T/gh-speed1.comment" || fail "speed gate result missing from the pull request"

# 5. Agent worktree (ORCA_WORKTREE_ID): kept even when called from elsewhere.
new_branch orca
export ORCA_WORKTREE_ID=test
ship orca "$T/main" || fail "ship in Orca worktree exited $?"
unset ORCA_WORKTREE_ID
expect_last "$T/out" "ship: merged PR #7 as *worktree kept at $T/wt-orca (running in an agent worktree)*"
[ -d "$T/wt-orca" ] || fail "agent worktree was removed"

# 6. Called from outside the worktree: worktree and branch removed.
new_branch outside
ship outside "$T/main" || fail "ship from outside exited $?"
expect_last "$T/out" "ship: merged PR #7 as *; merge attempts: 1; worktree and branch removed"
[ -d "$T/wt-outside" ] && fail "worktree not removed"
git -C "$T/main" rev-parse -q --verify refs/heads/outside >/dev/null && fail "local branch not deleted"

# 7. --keep-worktree keeps it as well.
new_branch keep
ship keep "$T/main" --keep-worktree || fail "--keep-worktree exited $?"
expect_last "$T/out" "ship: merged PR #7 as *worktree kept at $T/wt-keep (--keep-worktree)*"
[ -d "$T/wt-keep" ] || fail "--keep-worktree removed the worktree"

# 8. No recorded review: the reviewer runs; a request for changes stops the merge.
new_branch unreviewed1
RAWTONIC_REVIEWER=review-changes_requested ship unreviewed1 "$T/main" && fail "shipped without approval"
expect_last "$T/out" "ship: FAILED during review (exit 1)*"
git -C "$T/origin.git" rev-parse -q --verify refs/heads/unreviewed1 >/dev/null && fail "unapproved branch was pushed"

# 9. An approving reviewer: merged, and the verdict is in the pull request.
RAWTONIC_REVIEWER=review-approve ship unreviewed1 "$T/main" || fail "approved ship exited $?"
expect_last "$T/out" "ship: merged PR #7 as *"
grep -q "stub approve" "$T/gh-unreviewed1.body" || fail "review summary missing from the pull request"

# 10. --no-review merges without a reviewer and says why in the pull request.
new_branch unreviewed2
RAWTONIC_REVIEWER=false ship unreviewed2 "$T/main" --no-review "docs only" || fail "--no-review exited $?"
expect_last "$T/out" "ship: merged PR #7 as *"
grep -q "Skipped for .*: docs only" "$T/gh-unreviewed2.body" || fail "--no-review reason missing from the pull request"

# 11. A partial review (--base) is not stored and so does not approve the branch.
new_branch unreviewed3
echo more >"$T/wt-unreviewed3/more.txt"
git -C "$T/wt-unreviewed3" add more.txt
git -C "$T/wt-unreviewed3" commit -q -m "feat: more"
git -C "$T/wt-unreviewed3" rev-parse HEAD >"$(git -C "$T/wt-unreviewed3" rev-parse --git-dir)/rawtonic-check-passed"
(cd "$T/wt-unreviewed3" && RAWTONIC_REVIEWER=review-approve sh scripts/review.sh --base HEAD~1) >/dev/null 2>&1 ||
  fail "partial review exited $?"
RAWTONIC_REVIEWER=review-changes_requested ship unreviewed3 "$T/main" && fail "partial review approved the whole branch"
expect_last "$T/out" "ship: FAILED during review (exit 1)*"

# 12. An existing pull request (opened with --no-merge) gets the new verdict as a comment.
new_branch reship
ship reship "$T/wt-reship" --no-merge || fail "--no-merge exited $?"
ship reship "$T/main" || fail "re-ship exited $?"
grep -q "Verdict on" "$T/gh-reship.comment" || fail "existing pull request got no review comment"

# 13. A merged pull request of the same branch name is not reused: a new one is
# opened and merged under its own number.
new_branch again
echo https://github.com/rawtonic-app/rawtonic/pull/5 >"$T/gh-again"
echo MERGED >"$T/gh-again.state"
ship again "$T/main" || fail "re-used branch name exited $?"
expect_last "$T/out" "ship: merged PR #7 as *"
[ -f "$T/gh-again.comment" ] && fail "review note went to the merged pull request"
[ -f "$T/gh-again.body" ] || fail "no new pull request for a re-used branch name"

# 14. Another ship.sh holds the merge lock: nothing is merged.
new_branch locked
LOCK="$T/main/.git/rawtonic-ship.lock"
mkdir "$LOCK"
ship locked "$T/main" && fail "shipped while another ship held the lock"
expect_last "$T/out" "ship: FAILED during merge (exit 1)*"
[ -d "$LOCK" ] || fail "a failed ship removed the lock it did not take"
rmdir "$LOCK"
[ "$(git -C "$T/origin.git" log -1 --format=%s main)" = "Merge pull request #7: again" ] || fail "merged while locked"

# 15. A local main with commits that are not on origin/main: nothing is pushed.
new_branch ahead
git -C "$T/main" commit -q --allow-empty -m "chore: unpushed"
ship ahead "$T/main" && fail "shipped with an unpushed commit on main"
expect_last "$T/out" "ship: FAILED during merge (exit 1)*"
git -C "$T/origin.git" log --format=%s main | grep -q unpushed && fail "pushed main's unpushed commit"
git -C "$T/main" reset -q --hard origin/main

# 16. origin refuses the push of main: the local merge is undone.
new_branch refused
# shellcheck disable=SC2016  # the hook's own $ref
printf '#!/bin/sh\nwhile read -r _ _ ref; do [ "$ref" != refs/heads/main ] || exit 1; done\n' >"$T/origin.git/hooks/pre-receive"
chmod +x "$T/origin.git/hooks/pre-receive"
before=$(git -C "$T/main" rev-parse HEAD)
ship refused "$T/main" && fail "shipped although origin refused main"
expect_last "$T/out" "ship: FAILED during push main (exit 1); merge attempts: 1"
[ "$(git -C "$T/main" rev-parse HEAD)" = "$before" ] || fail "refused push left the merge on local main"
rm "$T/origin.git/hooks/pre-receive"
[ -d "$LOCK" ] && fail "lock left behind"

# 17. A change shipped by Codex (CODEX_THREAD_ID) is reviewed by Claude: the
# stored verdict and the pull request name reviewer and author; Codex may not
# review it, and Claude (CLAUDECODE=1) may not review Claude's own change.
review_as() { # env dir args... (review in DIR with only the given agent env)
  e=$1 d=$2; shift 2
  # shellcheck disable=SC2086  # $e is empty or one VAR=value word
  (cd "$d" && env -u CODEX_THREAD_ID -u CLAUDECODE $e RAWTONIC_REVIEWER=review-approve sh scripts/review.sh "$@") >"$T/out" 2>&1
}
new_branch unreviewed-codex
review_as CODEX_THREAD_ID=t "$T/wt-unreviewed-codex" --reviewer codex && fail "codex reviewed codex's change"
review_as CODEX_THREAD_ID=t "$T/wt-unreviewed-codex" || fail "review of codex's change exited $?"
gd=$(git -C "$T/wt-unreviewed-codex" rev-parse --git-dir); head=$(git -C "$T/wt-unreviewed-codex" rev-parse HEAD)
grep -q '"reviewer": "claude"' "$gd/rawtonic-review/$head.json" || fail "codex's change not routed to claude"
grep -q '"author": "codex"' "$gd/rawtonic-review/$head.json" || fail "author not stored"
ship unreviewed-codex "$T/main" || fail "ship of codex's change exited $?"
grep -q "Verdict on .* by claude (author: codex)" "$T/gh-unreviewed-codex.body" || fail "reviewer/author missing from the pull request"
new_branch unreviewed-claude
review_as CLAUDECODE=1 "$T/wt-unreviewed-claude" --reviewer claude && fail "claude reviewed claude's change"
review_as "CLAUDECODE=1 CODEX_THREAD_ID=t" "$T/wt-unreviewed-claude" --reviewer codex && fail "codex inside claude counted as claude"
review_as CLAUDECODE=1 "$T/wt-unreviewed-claude" --author codex --reviewer codex && fail "--author ignored"

# 18. The machine's switch (Codex limit): Claude then reviews Claude's change
# too, marked as a same-model review; switching back restores the refusal.
(cd "$T/wt-unreviewed-claude" && sh scripts/review.sh --default claude) >/dev/null || fail "--default claude exited $?"
(cd "$T/main" && sh scripts/review.sh --default) | grep -q "is claude" || fail "switch not shared across worktrees"
review_as CLAUDECODE=1 "$T/wt-unreviewed-claude" || fail "switched review exited $?"
gd=$(git -C "$T/wt-unreviewed-claude" rev-parse --git-dir); head=$(git -C "$T/wt-unreviewed-claude" rev-parse HEAD)
grep -q '"reviewer": "claude"' "$gd/rawtonic-review/$head.json" || fail "switch did not route to claude"
grep -q "Same-model review" "$gd/rawtonic-review/$head.json" || fail "same-model review not marked"
(cd "$T/main" && sh scripts/review.sh --default codex) >/dev/null || fail "--default codex exited $?"
review_as CLAUDECODE=1 "$T/wt-unreviewed-claude" --reviewer claude && fail "claude reviewed claude's change after switching back"

# 19. The real Claude invocation is read-only: a stub `claude` records its
# arguments and prompt; only read-only tools, no MCP servers, no settings, and
# the diff is in the prompt.
printf '#!/bin/sh\nprintf "%%s\\n" "$@" >"%s/claude-args"\ncat >"%s/claude-prompt"\necho %s\n' "$T" "$T" \
  "'{\"structured_output\": {\"verdict\": \"approve\", \"summary\": \"claude stub\", \"findings\": []}}'" >"$T/bin/claude"
chmod +x "$T/bin/claude"
new_branch unreviewed-real
(cd "$T/wt-unreviewed-real" && env -u RAWTONIC_REVIEWER -u CLAUDECODE CODEX_THREAD_ID=t sh scripts/review.sh) >"$T/out" 2>&1 || fail "stubbed claude review exited $?"
grep -qx "Read,Grep,Glob" "$T/claude-args" || fail "claude reviewer not limited to read-only tools"
grep -qx -- "--strict-mcp-config" "$T/claude-args" || fail "claude reviewer may load MCP servers"
grep -qx -- "--setting-sources" "$T/claude-args" || fail "claude reviewer loads user/project settings"
grep -q "unreviewed-real" "$T/claude-prompt" || fail "diff missing from the claude prompt"
previous=$(git -C "$T/wt-unreviewed-real" rev-parse HEAD)
grep -q '"branch": "unreviewed-real"' "$(git -C "$T/wt-unreviewed-real" rev-parse --git-dir)/rawtonic-review/$previous.json" || fail "branch not stored"
echo 'later-round sentinel' >"$T/wt-unreviewed-real/later.txt"
git -C "$T/wt-unreviewed-real" add later.txt
git -C "$T/wt-unreviewed-real" commit -q -m "fix: later round"
(cd "$T/wt-unreviewed-real" && env -u RAWTONIC_REVIEWER -u CLAUDECODE CODEX_THREAD_ID=t sh scripts/review.sh) >"$T/out" 2>&1 || fail "later claude review exited $?"
sed -n '/## Incremental diff since earlier review/,$p' "$T/claude-prompt" >"$T/incremental"
grep -q '+later-round sentinel' "$T/incremental" || fail "incremental diff missing from Claude prompt"
grep -q 'diff --git a/unreviewed-real.txt' "$T/incremental" && fail "incremental diff includes unchanged branch work"
rm "$T/bin/claude"

# The real ship entry point rejects restoring an absent pre-merge blob, then
# accepts only the named override and records it in the actual PR body.
new_branch guard-source
ship guard-source "$T/main" || fail "guard fixture source did not ship"
new_branch guard-revert
git -C "$T/wt-guard-revert" rm -q guard-source.txt
git -C "$T/wt-guard-revert" commit -q -m 'fix: intended revert'
gd=$(git -C "$T/wt-guard-revert" rev-parse --git-dir)
git -C "$T/wt-guard-revert" rev-parse HEAD >"$gd/rawtonic-check-passed"
ship guard-revert "$T/wt-guard-revert" --dry-run && fail "silent revert shipped"
grep -q 'this branch reverts guard-source.txt to before' "$T/out" || fail "missing revert reason"
ship guard-revert "$T/wt-guard-revert" --dry-run --allow-revert other.txt && fail "unrelated override accepted"
ship guard-revert "$T/wt-guard-revert" --no-merge --no-review 'test fixture' --allow-revert guard-source.txt || fail "intended revert rejected"
grep -q 'guard-source.txt' "$T/gh-guard-revert.body" || fail "revert override missing from body"

# main's CI is not green (a cancelled run counts as such): nothing is merged,
# except a named repair, whose reason goes into the pull request. Opening a
# pull request alone is allowed.
# --selected accepts the selected check's pass and says so in the pull request;
# without the option that pass is not enough.
new_branch selected
gd=$(git -C "$T/wt-selected" rev-parse --git-dir)
mv "$gd/rawtonic-check-passed" "$gd/rawtonic-check-selected"
ship selected "$T/wt-selected" --dry-run || fail "dry run without the full check exited $?"
grep -q "would run scripts/check.sh --brief (no pass" "$T/out" || fail "a selected pass counted as the full check"
ship selected "$T/main" --selected || fail "--selected exited $?"
expect_last "$T/out" "ship: merged PR #7 as *"
grep -q "Selected checks only" "$T/gh-selected.body" || fail "selected checks not named in the pull request"

new_branch red
before=$(git -C "$T/origin.git" rev-parse main)
for conclusion in failure cancelled; do
  echo "$conclusion" >"$T/gh-red.ci"
  ship red "$T/wt-red" && fail "shipped on a main whose CI is $conclusion"
  expect_last "$T/out" "ship: FAILED during preconditions (exit 1); merge attempts: 0"
  grep -q "main's CI is not green: .*: $conclusion (run-url)" "$T/out" || fail "no reason given for a $conclusion main"
done
rm "$T/gh-red.ci"
echo failure >"$T/gh-red.night"
ship red "$T/wt-red" && fail "shipped on a main whose night failed"
grep -q "main's CI is not green: nightly.yml .*: failure" "$T/out" || fail "red night: no reason given"
rm "$T/gh-red.night"
echo failure >"$T/gh-red.ci"
ship red "$T/wt-red" --main-red "" && fail "--main-red without a reason accepted"
ship red "$T/wt-red" --main-red --dry-run && fail "--main-red took --dry-run as its reason"
grep -q -- "--main-red needs the reason" "$T/out" || fail "--main-red --dry-run: no reason given"
ship red "$T/wt-red" --no-merge || fail "--no-merge on a red main exited $?"
rm "$T/gh-red.ci"
touch "$T/gh-red.offline"
ship red "$T/wt-red" --main-red "repairs CI" && fail "shipped although GitHub could not be asked"
grep -q "could not ask GitHub" "$T/out" || fail "unreachable GitHub: no reason given"
rm "$T/gh-red.offline"
[ "$(git -C "$T/origin.git" rev-parse main)" = "$before" ] || fail "main moved although its CI was not green"
echo failure >"$T/gh-red.ci"
ship red "$T/main" --main-red "repairs CI" || fail "--main-red exited $?"
expect_last "$T/out" "ship: merged PR #7 as *"
grep -q "Repair of main (--main-red): repairs CI" "$T/gh-red.comment" || fail "--main-red reason missing from the pull request"

# main turns red while the branch is reviewed: asked again before the push, and
# the local merge is undone.
new_branch unreviewed-turns-red
# shellcheck disable=SC2016  # the stub's own $1 and $GH_STATE
printf '#!/bin/sh\necho failure >"$GH_STATE.ci"\nexec review-approve "$1"\n' >"$T/bin/review-turns-red"
chmod +x "$T/bin/review-turns-red"
RAWTONIC_REVIEWER=review-turns-red ship unreviewed-turns-red "$T/main" && fail "shipped although main turned red"
expect_last "$T/out" "ship: FAILED during CI state of main (exit 1); merge attempts: 1"
[ "$(git -C "$T/main" rev-parse HEAD)" = "$(git -C "$T/origin.git" rev-parse main)" ] ||
  fail "a refused merge was left on local main"

# A second clone advances origin/main during the post-merge check. Use real
# Git pushes so the tests exercise the porcelain rejection status and rollback.
git clone -q "$T/origin.git" "$T/racer"
cat >"$T/main/scripts/check.sh" <<'EOF'
#!/bin/sh
set -eu
[ "$*" = '--brief --quick' ]
[ -d .git/rawtonic-ship.lock ]
git rev-parse HEAD^1 >>"$RACE_DIR/checks"
n=$(wc -l <"$RACE_DIR/checks")
[ "$n" -ne "${RACE_FAIL_CHECK:-0}" ] || exit 1
if [ "$n" -le "$RACE_PUSHES" ]; then
  git -C "$RACE_DIR" commit -q --allow-empty -m "chore: concurrent push"
  git -C "$RACE_DIR" push -q origin main
  # Fetch the object without updating origin/main to exercise Git's
  # "non-fast-forward" status when the remote tip is already known.
  if [ "${RACE_FETCH_OBJECT:-0}" = 1 ]; then
    git fetch -q "$RACE_DIR" main
  fi
fi
EOF
chmod +x "$T/main/scripts/check.sh"
git -C "$T/main" add scripts/check.sh
git -C "$T/main" commit -q -m 'test: stub post-merge check'
git -C "$T/main" push -q origin main

start_race() {
  new_branch "$1"
  git -C "$T/racer" pull -q --ff-only origin main
  git -C "$T/racer" commit -q --allow-empty -m "chore: advance main before shipping"
  git -C "$T/racer" push -q origin main
  : >"$T/racer/checks"
}

start_race retry
(RACE_DIR="$T/racer" RACE_PUSHES=1 RACE_FETCH_OBJECT=1 ship retry "$T/main") || fail "retry did not ship"
expect_last "$T/out" "ship: merged PR #7 as *; merge attempts: 2; worktree and branch removed"
grep -Fq '[rejected] (non-fast-forward)' "$T/out" || fail "retry did not exercise a known remote tip"
[ "$(wc -l <"$T/racer/checks")" -eq 2 ] || fail "post-merge check did not run twice"
[ "$(tail -n 1 "$T/racer/checks")" = "$(git -C "$T/origin.git" rev-parse main^1)" ] ||
  fail "pushed merge does not use the main tip checked after the retry"
[ ! -d "$LOCK" ] || fail "successful retry left the lock behind"

# main turns red after the check of the merged tree began: still nothing is pushed.
start_race retry-turns-red
# shellcheck disable=SC2016  # the hook's own variables
printf '#!/bin/sh\necho failure >"$RACE_CI"\n' >"$T/main/.git/hooks/post-merge"
chmod +x "$T/main/.git/hooks/post-merge"
(RACE_CI="$T/gh-retry-turns-red.ci" RACE_DIR="$T/racer" RACE_PUSHES=0 ship retry-turns-red "$T/main") &&
  fail "shipped although main turned red after the merge"
rm "$T/main/.git/hooks/post-merge"
expect_last "$T/out" "ship: FAILED during CI state of main (exit 1); merge attempts: 1"
[ "$(git -C "$T/main" rev-parse HEAD)" = "$(git -C "$T/origin.git" rev-parse main)" ] ||
  fail "a refused merge was left on local main after the check"

start_race retry-check-fails
(RACE_DIR="$T/racer" RACE_PUSHES=1 RACE_FAIL_CHECK=2 ship retry-check-fails "$T/main") &&
  fail "shipped despite a failing check on the retry"
expect_last "$T/out" "ship: FAILED during check of the merge with main (exit 1); merge attempts: 2"
[ "$(git -C "$T/main" rev-parse HEAD)" = "$(git -C "$T/origin.git" rev-parse main)" ] ||
  fail "failing check left the retry merge on local main"

start_race retry-limit
(RACE_DIR="$T/racer" RACE_PUSHES=3 ship retry-limit "$T/main") && fail "shipped despite three rejected pushes"
expect_last "$T/out" "ship: FAILED during push main (exit 1); merge attempts: 3"
grep -Fq 'origin/main kept moving; gave up after 3 merge attempts' "$T/out" || fail "retry limit message missing"
grep -Fq '[rejected] (fetch first)' "$T/out" || fail "retry limit did not exercise an unseen remote tip"
[ "$(wc -l <"$T/racer/checks")" -eq 3 ] || fail "retry limit did not stop after three checks"
[ "$(git -C "$T/main" rev-parse HEAD)" = "$(tail -n 1 "$T/racer/checks")" ] ||
  fail "exhausted retries left an unpushed merge on local main"
[ ! -d "$LOCK" ] || fail "exhausted retries left the lock behind"

if [ "$FAILS" != 0 ]; then
  printf 'last output:\n'; cat "$T/out"
  exit 1
fi
echo "ship.sh: all tests passed"
