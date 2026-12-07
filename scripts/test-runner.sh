#!/usr/bin/env bash
# Cargo target runner (see .cargo/config.toml).
#
# Runs every test and bench harness binary isolated from the caller's tmux
# server: TMUX, TMUX_PANE and GIT_PAW_BROKER_URL removed, and TMUX_TMPDIR set
# to a private directory. When the binary exits or the run is interrupted, the
# tmux server in that directory is killed and the directory removed. A harness
# binary sits in `deps/` (Cargo before 1.100) or in `build/<pkg>/<hash>/out/`
# (Cargo 1.100's build-dir layout); any other binary (`cargo run`) runs
# unchanged.
#
# bash, not sh: Debian's sh (dash) drops environment variables whose names
# hold a "-", such as CARGO_BIN_EXE_git-paw, which tests need to find the
# binary.

set -u

if [ $# -lt 1 ]; then
	echo "usage: $0 <binary> [args...]" >&2
	exit 2
fi

parent=$(dirname "$1")
case "$(basename "$parent")" in
deps) ;;
out)
	if [ "$(basename "$(dirname "$(dirname "$(dirname "$parent")")")")" != build ]; then
		exec "$@"
	fi
	;;
*) exec "$@" ;;
esac

# Same base as tests/helpers::socket_base(), so socket paths stay short
# whatever TMPDIR or TMUX_TMPDIR the caller has.
if [ -d /tmp ] && [ -w /tmp ]; then
	base=/tmp
else
	base=${TMPDIR:-/tmp}
	base=${base%/}
fi

dir=$(mktemp -d "$base/git-paw-tmux-run.XXXXXX") || exit 1
chmod 700 "$dir"
# The reaper's owner marker: pid, then start time as `ps -o lstart=` prints it.
start=$(ps -o lstart= -p $$ 2>/dev/null | sed 's/^ *//; s/ *$//')
printf '%s\n%s\n' "$$" "$start" >"$dir/owner.pid"

sock="$dir/tmux-$(id -u)/default"
len=$(printf %s "$sock" | wc -c | tr -d ' ')
if [ "$len" -gt 100 ]; then
	echo "test-runner: tmux socket path $sock is $len bytes, over the 100-byte limit" >&2
	rm -rf "$dir"
	exit 1
fi

cleanup() {
	(
		unset TMUX TMUX_PANE
		tmux -S "$sock" kill-server
	) >/dev/null 2>&1
	rm -rf "$dir"
}

# A background child ignores SIGINT when job control is off, so every signal
# reaches it as SIGTERM.
# shellcheck disable=SC2329 # invoked from the traps below
on_signal() {
	if [ -n "$child" ]; then
		kill -TERM "$child" 2>/dev/null
		wait "$child"
	fi
	cleanup
	exit $((128 + $1))
}
child=
trap 'on_signal 1' HUP
trap 'on_signal 2' INT
trap 'on_signal 15' TERM

# A background child's stdin defaults to /dev/null; keep the caller's.
exec 3<&0
(
	unset TMUX TMUX_PANE GIT_PAW_BROKER_URL
	TMUX_TMPDIR=$dir
	# Panes start $SHELL. A person's interactive shell can take seconds to
	# load its config, and every test pane pays that; bash starts at once.
	# Not /bin/sh: on Linux that is dash, which keeps running as `sh` under a
	# pane's command instead of handing over to it, so tests that wait for
	# the pane to show `sleep` never see it.
	SHELL=$BASH
	# The pause before a launched pane's boot prompt is submitted is 1.5 s by
	# default and paid once per pane; the suite's stand-in CLIs need none.
	GIT_PAW_SUBMIT_DELAY_MS=100
	export TMUX_TMPDIR SHELL GIT_PAW_SUBMIT_DELAY_MS
	exec "$@"
) <&3 3<&- &
child=$!
exec 3<&-

wait "$child"
status=$?
cleanup
exit "$status"
