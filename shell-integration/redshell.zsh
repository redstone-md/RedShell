# RedShell shell integration for zsh. Add to ~/.zshrc:
#   [[ -n "$REDSHELL_SESSION" ]] && source /path/to/redshell.zsh
[[ -n "${__redshell_loaded:-}" ]] && return
__redshell_loaded=1

__redshell_precmd() {
    local status=$?
    print -Pn "\e]133;D;${status}\a"
    print -Pn "\e]7;file://${HOST}${PWD// /%20}\a"
    print -Pn "\e]133;A\a"
}
__redshell_preexec() { print -Pn "\e]133;C\a"; }
autoload -Uz add-zsh-hook
add-zsh-hook precmd __redshell_precmd
add-zsh-hook preexec __redshell_preexec
PS1="$PS1%{$(print -Pn '\e]133;B\a')%}"
