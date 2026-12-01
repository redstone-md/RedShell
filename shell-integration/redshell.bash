# RedShell shell integration for bash.
# Reports the working directory (OSC 7) and command boundaries (OSC 133)
# so RedShell records exact commands and restores tabs in the right folder.
# RedShell loads it automatically (terminal.shell_integration); to load it
# yourself, add to ~/.bashrc:
#   [ -n "$REDSHELL_SESSION" ] && source /path/to/redshell.bash

[ -n "${__redshell_loaded:-}" ] && return
__redshell_loaded=1

__redshell_osc7() { printf '\e]7;file://%s%s\a' "${HOSTNAME:-localhost}" "${PWD// /%20}"; }
__redshell_prompt() {
    local status=$?
    printf '\e]133;D;%s\a' "$status"
    __redshell_osc7
    printf '\e]133;A\a'
}
PROMPT_COMMAND="__redshell_prompt${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
PS1="$PS1"'\[\e]133;B\a\]'
# Marks the start of command output.
trap 'printf "\e]133;C\a"' DEBUG
