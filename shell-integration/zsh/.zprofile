# See .zshenv in this folder.
if [[ -r "$REDSHELL_USER_ZDOTDIR/.zprofile" ]]; then
    __redshell_zdotdir="$ZDOTDIR"
    ZDOTDIR="$REDSHELL_USER_ZDOTDIR"
    . "$ZDOTDIR/.zprofile"
    ZDOTDIR="$__redshell_zdotdir"
    unset __redshell_zdotdir
fi
