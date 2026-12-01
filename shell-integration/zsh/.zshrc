# See .zshenv in this folder.
__redshell_dir="${ZDOTDIR:h}"
# A system zshrc (macOS) derives HISTFILE from ZDOTDIR, which was ours.
[[ "$HISTFILE" == "$ZDOTDIR"/* ]] && HISTFILE="$REDSHELL_USER_ZDOTDIR/${HISTFILE:t}"
ZDOTDIR="$REDSHELL_USER_ZDOTDIR"
unset REDSHELL_USER_ZDOTDIR
[[ -r "$ZDOTDIR/.zshrc" ]] && . "$ZDOTDIR/.zshrc"
. "$__redshell_dir/redshell.zsh"
unset __redshell_dir
