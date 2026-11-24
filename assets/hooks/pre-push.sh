#!/bin/sh
# >>> git-paw managed hook >>>
PAW_GD="${GIT_DIR:-$(git rev-parse --git-dir 2>/dev/null)}"
if [ -n "$PAW_GD" ] && [ -f "$PAW_GD/paw-agent-id" ]; then
echo 'error: git-paw agents must not push. The orchestrator handles merges.' >&2
exit 1
fi
# <<< git-paw managed hook <<<
