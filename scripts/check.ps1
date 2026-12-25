[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('core', 'workspace', 'release')]
    [string] $Scope,
    [switch] $StrictFormat,
    [string] $Python = 'python'
)
$ErrorActionPreference = 'Stop'
$arguments = @('-B', (Join-Path $PSScriptRoot 'check.py'), '--scope', $Scope)
if ($StrictFormat) { $arguments += '--strict-format' }
& $Python @arguments
exit $LASTEXITCODE
