#!/bin/sh
# Exercise the hooks with synthetic history and a local bare remote.
set -eu
hooks=$(cd "$(dirname "$0")/git-hooks" && pwd -P)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/rawtonic-hooks-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
export GIT_CONFIG_GLOBAL="$tmp/gitconfig" GIT_CONFIG_NOSYSTEM=1
git config --global user.name Test
git config --global user.email test@users.noreply.github.com
git config --global init.defaultBranch main

git init -q --bare "$tmp/remote.git"
git clone -q "$tmp/remote.git" "$tmp/checkout" 2>/dev/null
cd "$tmp/checkout"
tree=$(git mktree </dev/null)
public=$(git commit-tree "$tree" -m public)
other=$(git commit-tree "$tree" -m other)
tip=$(git commit-tree "$tree" -p "$public" -m tip)
foreign=$(git commit-tree "$tree" -p "$other" -m foreign)
mixed=$(git commit-tree "$tree" -p "$tip" -p "$foreign" -m mixed)
git reset -q --hard "$tip"
git push -q origin main
git tag -m foreign foreign "$foreign"
git tag -m public public "$tip"
git tag -m nested nested refs/tags/public 2>/dev/null
git worktree add -q --detach "$tmp/old worktree" "$foreign"
git clone -q --depth 1 "file://$tmp/remote.git" "$tmp/shallow"

# Substitute the fixture's root so the test needs neither the real history
# nor a network connection, even when run in shallow CI checkouts.
common=$(git rev-parse --path-format=absolute --git-common-dir)
installed="$common/rawtonic-hooks"
mkdir "$installed" "$tmp/bin"
sed "s/793676167f596c1f4aba99c02004c07cea52fbfe/$public/g" \
  "$hooks/pre-push" >"$installed/pre-push"
chmod +x "$installed/pre-push"
if [ -f "$hooks/commit-msg" ]; then
  cp "$hooks/commit-msg" "$installed/commit-msg"
fi
git config --local core.hooksPath "$installed"
# Make the preserved secret check deterministic regardless of the host.
cat >"$tmp/bin/gitleaks" <<'STUB'
#!/bin/sh
[ "${FAIL_SECRET_SCAN:-0}" = 0 ]
STUB
chmod +x "$tmp/bin/gitleaks"
export PATH="$tmp/bin:$PATH"

failed=0
expect() { # label expected status expected output command...
  label=$1 expected=$2 message=$3
  shift 3
  actual=0
  "$@" >"$tmp/out" 2>&1 || actual=$?
  if [ "$actual" != "$expected" ] ||
    { [ -n "$message" ] && ! grep -Fq -- "$message" "$tmp/out"; }; then
    printf 'FAIL %s (exit %s, expected %s)\n' "$label" "$actual" "$expected"
    cat "$tmp/out"
    failed=1
    return 0
  fi
  printf 'ok %s\n' "$label"
}

# shellcheck disable=SC2329  # invoked by expect
push_hook() { # worktree ref object remote object
  printf '%s %s %s %s\n' "$2" "$3" "$2" "$4" |
    (cd "$1" && "$(git config --path --get core.hooksPath)/pre-push" origin https://github.com/test/project)
}
here=$PWD
zero=0000000000000000000000000000000000000000
expect 'public branch' 0 '' push_hook "$here" refs/heads/test "$tip" "$zero"
expect 'public nested tag' 0 '' push_hook "$here" refs/tags/nested "$(git rev-parse refs/tags/nested)" "$zero"
expect 'other root from old worktree' 1 'git rebase --onto origin/main' \
  push_hook "$tmp/old worktree" refs/heads/test "$foreign" "$zero"
expect 'force push with mixed roots' 1 'git rebase --onto origin/main' \
  push_hook "$here" refs/heads/main "$mixed" "$tip"
expect 'tag on other root' 1 'git rebase --onto origin/main' \
  push_hook "$here" refs/tags/foreign "$(git rev-parse refs/tags/foreign)" "$zero"
expect 'deletion' 0 '' push_hook "$here" refs/heads/obsolete "$zero" "$foreign"
git -C "$tmp/shallow" config --local core.hooksPath "$installed"
expect 'shallow history' 1 'shallow' push_hook "$tmp/shallow" refs/heads/test "$tip" "$zero"
git -C "$tmp/shallow" fetch -q --deepen=1 origin
expect 'root visible after deepening' 0 '' push_hook "$tmp/shallow" refs/heads/test "$tip" "$zero"

bad_email=$(GIT_AUTHOR_EMAIL=test@example.org git commit-tree "$tree" -p "$tip" -m bad-email)
expect 'noreply check' 1 'without a noreply address' push_hook "$here" refs/heads/test "$bad_email" "$tip"
FAIL_SECRET_SCAN=1 expect 'secret check' 1 'gitleaks found' push_hook "$here" refs/heads/test "$tip" "$zero"

expect 'real trailer in old worktree' 1 'Co-Authored-By' \
  git -C "$tmp/old worktree" commit -q --allow-empty -m subject -m 'cO-aUTHORED-bY: Test <test@example.org>'
expect 'words in commit body' 0 '' git commit -q --allow-empty -m subject \
  -m "$(printf '%s\n' 'This paragraph mentions the trailer.' 'Co-Authored-By: is an example.' 'More prose follows.')"
contribution=$(printf '%s\n' contribution '' 'Co-Authored-By: Test <test@example.org>' |
  git commit-tree "$tree" -p "$tip")
expect 'merge of a foreign commit with a trailer' 0 '' git merge -q --no-ff --no-edit "$contribution"

exit "$failed"
