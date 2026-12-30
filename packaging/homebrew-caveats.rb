# The caveats Homebrew prints after installing or upgrading git-paw 0.24.0.
#
# dist writes the formula and has no setting for caveats, so this block is
# added by hand: after the release job commits the formula to
# bearicorn/homebrew-tap, paste the method into the `GitPaw` class there. The
# next release's job writes the formula anew, without it. The release steps
# are in AGENTS.md.
def caveats
  <<~EOS
    git-paw 0.24.0 is a breaking release. It lands the branches agents built,
    and starts no agents until 0.25.0:
      https://github.com/bearicorn/git-paw#why-git-paw-changed

    Stop your 0.23.0 sessions before you use it.

    If you run batches of agents, stay on 0.23.0 until 0.25.0. Before you
    upgrade:
      brew pin git-paw
    If you upgraded already:
      brew uninstall git-paw
      cargo install git-paw --version 0.23.0 --locked
  EOS
end
