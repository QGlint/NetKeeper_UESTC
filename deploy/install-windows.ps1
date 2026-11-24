#Requires -RunAsAdministrator
param(
    [Parameter(Position = 0)]
    [string]$Binary = ".\netkeeper-uestc.exe"
)

$ErrorActionPreference = "Stop"
$sourceBinary = (Resolve-Path -LiteralPath $Binary).Path
$installDir = Join-Path $env:ProgramData "NetKeeperUESTC"
$executable = Join-Path $installDir "netkeeper-uestc.exe"
$configPath = Join-Path $installDir "config.toml"
$taskName = "NetKeeperUESTC"

# Restrict modification of the executable and access to the configuration.
$acl = New-Object System.Security.AccessControl.DirectorySecurity
$acl.SetAccessRuleProtection($true, $false)
$acl.SetOwner((New-Object System.Security.Principal.SecurityIdentifier("S-1-5-32-544")))
foreach ($sidValue in @("S-1-5-18", "S-1-5-32-544")) {
    $sid = New-Object System.Security.Principal.SecurityIdentifier($sidValue)
    $rule = New-Object System.Security.AccessControl.FileSystemAccessRule(
        $sid, "FullControl", "ContainerInherit, ObjectInherit", "None", "Allow"
    )
    $acl.AddAccessRule($rule)
}
if (!(Test-Path -LiteralPath $installDir)) {
    [void][System.IO.Directory]::CreateDirectory($installDir, $acl)
} else {
    $dirInfo = Get-Item -LiteralPath $installDir -Force
    if (($dirInfo.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -or
        !$dirInfo.PSIsContainer) {
        throw "The install path must be a regular directory: $installDir"
    }
    $existingAcl = Get-Acl -LiteralPath $installDir
    $systemAndAdmins = @("S-1-5-18", "S-1-5-32-544")
    $owner = $existingAcl.GetOwner([System.Security.Principal.SecurityIdentifier]).Value
    if ($owner -notin $systemAndAdmins -or !$existingAcl.AreAccessRulesProtected) {
        throw "The existing install directory must be administrator-owned and have a protected ACL: $installDir"
    }
    foreach ($rule in $existingAcl.GetAccessRules($true, $true, [System.Security.Principal.SecurityIdentifier])) {
        if ($rule.IdentityReference.Value -notin $systemAndAdmins) {
            throw "The existing install directory permits access by another account: $installDir"
        }
    }
}

if (!(Test-Path -LiteralPath $configPath)) {
    & $sourceBinary --config $configPath setup --cli
    if ($LASTEXITCODE -ne 0) { throw "Setup did not save the configuration." }
}

if (Get-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue) {
    Stop-ScheduledTask -TaskName $taskName
}
Copy-Item -LiteralPath $sourceBinary -Destination $executable -Force

$action = New-ScheduledTaskAction -Execute $executable -Argument ('--config "{0}" run' -f $configPath)
$principal = New-ScheduledTaskPrincipal -UserId "S-1-5-18" -LogonType ServiceAccount
$trigger = New-ScheduledTaskTrigger -AtStartup
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
    -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew `
    -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)
Register-ScheduledTask -TaskName $taskName -Action $action -Principal $principal `
    -Trigger $trigger -Settings $settings -Force
Start-ScheduledTask -TaskName $taskName
