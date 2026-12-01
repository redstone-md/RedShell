# RedShell shell integration for PowerShell. RedShell loads it automatically
# (terminal.shell_integration); to load it yourself, add to $PROFILE:
#   if ($env:REDSHELL_SESSION) { . /path/to/redshell.ps1 }
if ($Global:__RedShellLoaded) { return }
$Global:__RedShellLoaded = $true
$Global:__RedShellOrigPrompt = $function:prompt
function Global:prompt {
    $ok = $?
    $code = if ($ok) { 0 } else { 1 }
    $esc = [char]27; $bel = [char]7
    $loc = $executionContext.SessionState.Path.CurrentLocation
    $out = "$esc]133;D;$code$bel"
    if ($loc.Provider.Name -eq 'FileSystem') {
        # Working directory as OSC 9;9, the form Windows Terminal reads.
        $out += "$esc]9;9;`"$($loc.ProviderPath)`"$bel"
    }
    $out += "$esc]133;A$bel"
    $out + (& $Global:__RedShellOrigPrompt) + "$esc]133;B$bel"
}
