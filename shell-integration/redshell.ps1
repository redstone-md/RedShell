# RedShell shell integration for PowerShell. Add to $PROFILE:
#   if ($env:REDSHELL_SESSION) { . /path/to/redshell.ps1 }
$Global:__RedShellOrigPrompt = $function:prompt
function Global:prompt {
    $ok = $?
    $code = if ($ok) { 0 } else { 1 }
    $esc = [char]27; $bel = [char]7
    $loc = $executionContext.SessionState.Path.CurrentLocation
    $out = "$esc]133;D;$code$bel"
    if ($loc.Provider.Name -eq 'FileSystem') {
        $out += "$esc]7;file://$env:COMPUTERNAME/$($loc.ProviderPath -replace '\\','/')$bel"
    }
    $out += "$esc]133;A$bel"
    $out + (& $Global:__RedShellOrigPrompt) + "$esc]133;B$bel"
}
