# RedShell starts zsh with ZDOTDIR pointing here. Each file in this folder
# runs the user's own file from their ZDOTDIR (REDSHELL_USER_ZDOTDIR, else
# $HOME) with ZDOTDIR set to it; .zshrc then loads RedShell's integration
# and leaves ZDOTDIR at the user's folder for .zlogin and later shells.
__redshell_zdotdir="$ZDOTDIR"
ZDOTDIR="${REDSHELL_USER_ZDOTDIR:-$HOME}"
[[ "$ZDOTDIR" != "$__redshell_zdotdir" && -r "$ZDOTDIR/.zshenv" ]] && . "$ZDOTDIR/.zshenv"
# The user's .zshenv may move ZDOTDIR; their other files live there.
REDSHELL_USER_ZDOTDIR="$ZDOTDIR"
ZDOTDIR="$__redshell_zdotdir"
unset __redshell_zdotdir
