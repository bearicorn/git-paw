#!/bin/sh
# >>> git-paw managed hook >>>
# Rewrite reporter: after a finished rebase, publishes one agent.artifact
# with status "rewritten", the new tip and the union of the rewritten
# commits' files. An amend already published through post-commit, so it
# publishes nothing here; neither do the orchestrator's own rewrites.
PAW_GD="${GIT_DIR:-$(git rev-parse --git-dir 2>/dev/null)}"
if [ "${1:-}" = "rebase" ] && [ -n "$PAW_GD" ] && [ -f "$PAW_GD/paw-agent-id" ] \
&& [ "${GIT_PAW_ACTOR:-}" != "orchestrator" ]; then
. "$PAW_GD/paw-agent-id"
PAW_SHA=$(git rev-parse HEAD 2>/dev/null)
# stdin lines are "<old-sha> <new-sha> [extra]"; diff-tree reads no index.
FILES=$(while read -r _old PAW_NEW _rest; do
if git rev-parse -q --verify "$PAW_NEW^2" >/dev/null 2>&1; then
git diff-tree --no-commit-id --name-only -r "$PAW_NEW^1" "$PAW_NEW" 2>/dev/null
else
git diff-tree --no-commit-id --name-only -r --root "$PAW_NEW" 2>/dev/null
fi
done | sort -u | awk '{printf "%s\"%s\"", (NR>1?",":""), $0}')
curl -s --connect-timeout 1 --max-time 3 -X POST "$PAW_BROKER_URL/publish" \
-H 'Content-Type: application/json' \
-d "{\"type\":\"agent.artifact\",\"agent_id\":\"$PAW_AGENT_ID\",\"payload\":{\"status\":\"rewritten\",\"exports\":[],\"modified_files\":[$FILES],\"sha\":\"$PAW_SHA\"}}" \
>/dev/null 2>&1 || true
fi
# <<< git-paw managed hook <<<
