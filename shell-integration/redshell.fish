# RedShell shell integration for fish. RedShell loads it automatically
# (terminal.shell_integration); to load it yourself, add to
# ~/.config/fish/config.fish:
#   if set -q REDSHELL_SESSION; source /path/to/redshell.fish; end
if not set -q __redshell_loaded
    set -g __redshell_loaded 1
    function __redshell_prompt --on-event fish_prompt
        printf '\e]133;D;%s\a' $status
        printf '\e]7;file://%s%s\a' (hostname) (string replace -a ' ' '%20' $PWD)
        printf '\e]133;A\a'
    end
    function __redshell_preexec --on-event fish_preexec
        printf '\e]133;C\a'
    end
    functions -c fish_prompt __redshell_orig_prompt
    function fish_prompt
        __redshell_orig_prompt
        printf '\e]133;B\a'
    end
end
