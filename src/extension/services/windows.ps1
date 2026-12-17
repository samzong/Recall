$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$scheduler = New-Object -ComObject Schedule.Service
$scheduler.Connect()
$folder = $scheduler.GetFolder('\')
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$name = "Recall-$sid-$env:RECALL_SERVICE_ID"
$binary = $env:RECALL_SERVICE_BINARY
$arguments = '--recall-service-run "{0}" "{1}"' -f $env:RECALL_SERVICE_LAUNCH, $env:RECALL_SERVICE_CORE
$source = 'io.recall.services'
$ready = Join-Path $env:RECALL_SERVICE_LAUNCH 'ready'

function Get-Registration {
    try {
        $folder.GetTask($name)
    } catch {
        if ($_.Exception.GetBaseException().HResult -ne -2147024894) { throw }
    }
}
$task = Get-Registration

if ($env:RECALL_SERVICE_OPERATION -in 'available','register') {
    if ($task) { throw "Task $name already exists." }
    if ($binary -match '%|\$\(' -or $arguments -match '%|\$\(') {
        throw 'Task Scheduler paths cannot contain percent signs or $('
    }
    if ($env:RECALL_SERVICE_OPERATION -eq 'available') { return }
    $definition = $scheduler.NewTask(0)
    $definition.RegistrationInfo.Source = $source
    $definition.Principal.UserId = $sid
    $definition.Principal.LogonType = 3
    $definition.Principal.RunLevel = 0
    $trigger = $definition.Triggers.Create(9)
    $trigger.UserId = $sid
    $settings = $definition.Settings
    $settings.MultipleInstances = 2
    $settings.DisallowStartIfOnBatteries = $false
    $settings.StopIfGoingOnBatteries = $false
    $settings.ExecutionTimeLimit = 'PT0S'
    $settings.RestartInterval = 'PT1M'
    $settings.RestartCount = 3
    $action = $definition.Actions.Create(0)
    $action.Path = $binary
    $action.Arguments = $arguments
    $task = $folder.RegisterTaskDefinition($name, $definition, 2, $sid, $null, 3, $null)
    $null = $task.Run($null)
    return
}

function Get-Worker {
    $file = [IO.Path]::GetFileName($binary)
    Get-CimInstance Win32_Process -Filter "Name = '$file'" | Where-Object {
        $_.CommandLine -and
        $_.CommandLine.EndsWith(" $arguments", [StringComparison]::OrdinalIgnoreCase)
    }
}

$matchesJob = $false
$enabled = $false
if ($task) {
    $definition = $task.Definition
    $matchesJob = $definition.RegistrationInfo.Source -eq $source -and
        $definition.Actions.Count -eq 1 -and $definition.Actions.Item(1).Path -eq $binary -and
        $definition.Actions.Item(1).Arguments -eq $arguments
    $enabled = $task.Enabled -and $definition.Triggers.Count -eq 1 -and
        $definition.Triggers.Item(1).Type -eq 9 -and $definition.Triggers.Item(1).Enabled
}
if ($env:RECALL_SERVICE_OPERATION -eq 'status') {
    $workers = @(Get-Worker)
    if ($workers.Count -gt 1) { $matchesJob = $false }
    $stale = $false
    $workerId = $null
    if ($workers.Count -eq 1) {
        $workerId = $workers[0].ProcessId
        if ($workers[0].ExecutablePath -ne $binary) {
            $matchesJob = $false
        }
        if ([IO.File]::Exists($ready) -and [IO.File]::GetLastWriteTimeUtc($ready) -lt $workers[0].CreationDate.ToUniversalTime()) {
            $stale = $true
        }
    }
    @{enabled = $enabled; pid = $workerId; matches = $matchesJob; stale = $stale} | ConvertTo-Json -Compress
    return
}
if ($env:RECALL_SERVICE_OPERATION -ne 'unregister') { throw 'Unknown service operation.' }
if ($task) {
    if (!$matchesJob) { throw "Task $name does not match $binary. Check Task Scheduler." }
    $task.Enabled = $false
}
function Test-RemainingProcess {
    if (Get-Worker) { return $true }
    if (![IO.File]::Exists($ready)) { return $false }
    [uint32]$workerId = 0
    if (![uint32]::TryParse([IO.File]::ReadAllText($ready), [ref]$workerId) -or !$workerId) { return $false }
    $since = [IO.File]::GetLastWriteTimeUtc($ready).AddMilliseconds(-1)
    $processes = Get-CimInstance Win32_Process -Filter "ProcessId = $workerId OR ParentProcessId = $workerId"
    $parent = $processes | Where-Object { $_.ProcessId -eq $workerId }
    foreach ($process in $processes) {
        if ($process.ParentProcessId -ne $workerId) { continue }
        $created = $process.CreationDate.ToUniversalTime()
        if ($created -ge $since -and (!$parent -or $created -lt $parent.CreationDate.ToUniversalTime())) {
            return $true
        }
    }
    return $false
}

$timer = [Diagnostics.Stopwatch]::StartNew()
while (($task -and $task.GetInstances(0).Count -gt 0) -or (Test-RemainingProcess)) {
    if ($timer.Elapsed.TotalSeconds -ge 20) {
        throw "Task $name is still running. Wait for $binary to exit and retry."
    }
    Start-Sleep -Milliseconds 200
}
if ($task) {
    $folder.DeleteTask($name, 0)
    if ((Get-Registration) -or (Test-RemainingProcess)) {
        throw "Task $name or a worker remains after removal. Check Task Scheduler and retry."
    }
}
