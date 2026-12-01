# RedShell shell integration for zsh. RedShell loads it automatically
# (terminal.shell_integration); to load it yourself, add to ~/.zshrc:
#   [[ -n "$REDSHELL_SESSION" ]] && source /path/to/redshell.zsh
[[ -n "${__redshell_loaded:-}" ]] && return
__redshell_loaded=1

__redshell_precmd() {
    local ret=$?
    printf '\e]133;D;%s\a' "$ret"
    printf '\e]7;file://%s%s\a' "$HOST" "${PWD// /%20}"
    printf '\e]133;A\a'
}
__redshell_preexec() { printf '\e]133;C\a'; }
autoload -Uz add-zsh-hook
add-zsh-hook precmd __redshell_precmd
add-zsh-hook preexec __redshell_preexec
PS1="$PS1%{$(printf '\e]133;B\a')%}"
