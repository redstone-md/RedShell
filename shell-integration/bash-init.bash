# Started by RedShell as `bash --init-file <this file>`: runs the user's
# startup files the way bash itself would, then RedShell's integration.
# `--init-file` replaces ~/.bashrc and is ignored by login shells, so a
# login shell is asked for through REDSHELL_SHELL_LOGIN instead of `-l`.
if [ -n "${REDSHELL_SHELL_LOGIN:-}" ]; then
    unset REDSHELL_SHELL_LOGIN
    [ -r /etc/profile ] && . /etc/profile
    if [ -r ~/.bash_profile ]; then
        . ~/.bash_profile
    elif [ -r ~/.bash_login ]; then
        . ~/.bash_login
    elif [ -r ~/.profile ]; then
        . ~/.profile
    fi
else
    [ -r ~/.bashrc ] && . ~/.bashrc
fi
. "${BASH_SOURCE[0]%[/\\]*}/redshell.bash"
