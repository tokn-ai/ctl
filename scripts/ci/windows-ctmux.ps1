param(
  [string]$BinaryDirectory = 'target/debug',
  [switch]$IncludeWsl
)

$ErrorActionPreference = 'Stop'
$fixture = Join-Path (Resolve-Path 'target').ProviderPath ('windows-ctmux-' + [guid]::NewGuid())
$ctmux = Join-Path $fixture 'ctmux.exe'
$ctl = Join-Path $fixture 'ctl.exe'
$fixtureDaemon = Join-Path $fixture 'ctmuxd.exe'

function Invoke-Native {
  param([string]$Program, [string[]]$Arguments)
  # Capturing the short-lived CLI also checks that its detached daemon does not
  # inherit unrelated output handles and keep these streams open after exit.
  $start = [Diagnostics.ProcessStartInfo]::new($Program)
  $start.UseShellExecute = $false
  $start.WorkingDirectory = $env:SystemRoot
  $start.Environment['CTL_DATA_DIR'] = Join-Path $fixture 'data'
  $start.Environment['CTL_CONFIG_DIR'] = Join-Path $fixture 'config'
  $start.Environment['CTL_HOSTS_PATH'] = Join-Path $fixture 'hosts.json'
  $start.Environment['CTMUX_RUNTIME_DIR'] = Join-Path $fixture 'runtime'
  $start.Environment.Remove('CTMUXD_BIN') | Out-Null
  $start.Environment['USERPROFILE'] = $fixture
  $start.Environment['HOME'] = $fixture
  $start.RedirectStandardInput = $true
  $start.RedirectStandardOutput = $true
  $start.RedirectStandardError = $true
  foreach ($argument in $Arguments) { $start.ArgumentList.Add($argument) }
  $process = [Diagnostics.Process]::new()
  $process.StartInfo = $start
  $started = $false
  try {
    $started = $process.Start()
    if (-not $started) { throw "Could not start $Program" }
    $stdout = $process.StandardOutput.ReadToEndAsync()
    $stderr = $process.StandardError.ReadToEndAsync()
    $process.StandardInput.Close()
    if (-not $process.WaitForExit(45000)) { throw "$Program $($Arguments -join ' ') timed out" }
    if (-not $stdout.Wait(5000) -or -not $stderr.Wait(5000)) {
      throw "$Program $($Arguments -join ' ') left its captured streams open after exit"
    }
    if ($process.ExitCode -ne 0) {
      throw "$Program $($Arguments -join ' ') exited $($process.ExitCode):`n$($stdout.Result)`n$($stderr.Result)"
    }
    if ($stderr.Result.Length -gt 0) { [Console]::Error.Write($stderr.Result) }
    if ($stdout.Result.Length -gt 0) { return $stdout.Result.TrimEnd() }
  } finally {
    if ($started -and -not $process.HasExited) {
      $process.Kill($true)
      $process.WaitForExit(5000) | Out-Null
    }
    $process.Dispose()
  }
}

function Invoke-Ctmux {
  param([string[]]$Arguments)
  Invoke-Native -Program $ctmux -Arguments $Arguments
}

try {
  New-Item -ItemType Directory -Path $fixture | Out-Null
  # Exercise sibling discovery while keeping daemon cleanup specific to this run.
  foreach ($binary in @('ctmux.exe', 'ctl.exe', 'ctmuxd.exe')) {
    Copy-Item -LiteralPath (Join-Path $BinaryDirectory $binary) -Destination $fixture
  }
  $hosts = Invoke-Native -Program $ctl -Arguments @('host', 'list', '--json') | ConvertFrom-Json
  if ('local-wsl' -notin $hosts.host.host_id) { throw 'Missing built-in local-wsl host' }
  Invoke-Ctmux -Arguments @('new', '-d', '--name', 'smoke', '--', 'cmd.exe', '/D', '/Q')
  Invoke-Native -Program $ctl -Arguments @('session', 'create', 'default')
  $profiles = @('cmd', 'powershell', 'pwsh', 'mingw')
  if ($IncludeWsl) { $profiles += 'wsl' }
  foreach ($profileName in $profiles) {
    Invoke-Ctmux -Arguments @('new', '-d', '--name', $profileName, '--shell', $profileName)
  }
  $sessions = Invoke-Native -Program $ctl -Arguments @('ctmux', 'list', '--json') | ConvertFrom-Json
  foreach ($name in @('smoke', 'default') + $profiles) {
    if (-not ($sessions | Where-Object { $_.name -eq $name -and $_.status -eq 'running' })) {
      throw "ctl ctmux did not find a running $name session"
    }
  }
  # Verify a one-shot write to the cmd.exe fixture through ConPTY. Match the
  # command's output on its own line so an echoed input line cannot pass.
  $panes = @(Invoke-Native -Program $ctl -Arguments @('pane', 'list', 'smoke', '--json') | ConvertFrom-Json)
  if ($panes.Count -ne 1 -or -not $panes[0].terminal_id) { throw 'Expected one smoke pane' }
  $id = $panes[0].terminal_id
  $text = 'echo ctl-pane-send-ok'
  $receipt = Invoke-Native -Program $ctl -Arguments @('pane', 'send', $id, $text, '--enter', '--if-idle', '--json') | ConvertFrom-Json
  if ($receipt.terminal_id -ne $id -or $receipt.bytes_written -ne ($text.Length + 1)) {
    throw 'Unexpected input receipt'
  }
  $deadline = [DateTime]::UtcNow.AddSeconds(10)
  while ($true) {
    $capture = Invoke-Native -Program $ctl -Arguments @('pane', 'capture', $id, '--json') | ConvertFrom-Json
    if ($capture.text -match '(?m)^ctl-pane-send-ok\r?$') { break }
    if ([DateTime]::UtcNow -ge $deadline) { throw 'Missing cmd.exe output from pane send' }
    Start-Sleep -Milliseconds 100
  }

  if ($IncludeWsl) {
    # A separate named pipe lets both hosts use the same session name.
    $prefix = @('-H', 'local-wsl', 'ctmux')
    Invoke-Native -Program $ctl -Arguments ($prefix + @('new', '-d', '--name', 'smoke'))
    $raw = Invoke-Native -Program $ctl -Arguments ($prefix + @('list', '--json'))
    $linux = ConvertFrom-Json -InputObject $raw -NoEnumerate
    if ($linux.Count -ne 1 -or $linux[0].status -ne 'running' -or $linux[0].name -ne 'smoke' -or
        $linux[0].session_id -in $sessions.session_id) {
      throw "WSL sessions must be isolated from Windows sessions. Observed $raw"
    }
    Invoke-Native -Program $ctl -Arguments ($prefix + @('split', $linux[0].terminal_id, '--cwd', '/tmp',
      '--', '/bin/sh', '-c', 'test "$PWD" = /tmp && exec /bin/sh')) | Out-Null
    $view = Invoke-Native -Program $ctl -Arguments ($prefix + @('view', $linux[0].session_id)) | ConvertFrom-Json
    if ($view.terminals.Count -ne 2) { throw 'The WSL split did not retain both Linux terminals' }
    foreach ($pane in $view.terminals) {
      Invoke-Native -Program $ctl -Arguments ($prefix + @('kill-terminal', $pane.terminal_id))
    }
  }
  Invoke-Ctmux -Arguments @('state', 'smoke')
  foreach ($session in $sessions) { Invoke-Ctmux -Arguments @('kill', $session.session_id) }
} finally {
  foreach ($process in @(Get-Process ctmuxd -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $fixtureDaemon })) {
    if (-not $process.HasExited) {
      $process.Kill($true)
      if (-not $process.WaitForExit(5000)) { throw 'Fixture ctmuxd did not exit' }
    }
    $process.Dispose()
  }
  if (Test-Path -LiteralPath $fixture) { Remove-Item -LiteralPath $fixture -Recurse -Force }
}
