# media-helper.ps1 - помічник картки «Зараз грає». Запускається віджетом у Windows PowerShell 5.1
# (системна панель медіа Windows - це WinRT, а PowerShell 7 WinRT не підтримує).
# Раз на ~0,7 с пише рядок JSON зі станом у stdout (лише коли щось змінилось), команди бере з файла -CmdFile
# (toggle / next / prev). Сам завершується, коли зникає процес віджета.
param([int]$ParentPid, [string]$CmdFile)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
function Out-Line([string]$s) { [Console]::Out.WriteLine($s); [Console]::Out.Flush() }
try {
    Add-Type -AssemblyName System.Runtime.WindowsRuntime
    $null = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager, Windows.Media.Control, ContentType = WindowsRuntime]
    $null = [Windows.Storage.Streams.IRandomAccessStreamWithContentType, Windows.Storage.Streams, ContentType = WindowsRuntime]
    $asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } | Select-Object -First 1
    function Wait-Op($op, [Type]$t) { $task = $asTask.MakeGenericMethod($t).Invoke($null, @($op)); if (-not $task.Wait(5000)) { throw 'timeout' }; $task.Result }
    $mgrT = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager]
    $propT = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties]
    $mgr = Wait-Op ($mgrT::RequestAsync()) $mgrT
}
catch { Out-Line ('{"error":' + (ConvertTo-Json ([string]$_.Exception.Message)) + '}'); exit 1 }

$last = ''; $artKey = ''; $tries = 0
while ($true) {
    if (-not (Get-Process -Id $ParentPid -ErrorAction SilentlyContinue)) { break }
    try {
        $s = $mgr.GetCurrentSession()
        if ($CmdFile -and (Test-Path -LiteralPath $CmdFile)) {
            $c = ([string](Get-Content -LiteralPath $CmdFile -Raw)).Trim(); Remove-Item -LiteralPath $CmdFile -Force -ErrorAction SilentlyContinue
            if ($s) {
                switch ($c) {
                    'toggle' { [void](Wait-Op ($s.TryTogglePlayPauseAsync()) ([bool])) }
                    'next' { [void](Wait-Op ($s.TrySkipNextAsync()) ([bool])) }
                    'prev' { [void](Wait-Op ($s.TrySkipPreviousAsync()) ([bool])) }
                }
                Start-Sleep -Milliseconds 300
            }
        }
        if (-not $s) { $o = [ordered]@{ on = $false } }
        else {
            $p = Wait-Op ($s.TryGetMediaPropertiesAsync()) $propT
            $pb = $s.GetPlaybackInfo()
            $o = [ordered]@{ on = $true; app = [string]$s.SourceAppUserModelId; title = [string]$p.Title; artist = [string]$p.Artist
                playing = ([string]$pb.PlaybackStatus -eq 'Playing'); next = [bool]$pb.Controls.IsNextEnabled; prev = [bool]$pb.Controls.IsPreviousEnabled
            }
        }
        $j = ConvertTo-Json $o -Compress
        # обкладинку шлемо окремим рядком і лише коли змінився трек (YouTube дає її із запізненням - кілька спроб)
        $k = "$($o.app)|$($o.title)|$($o.artist)"
        if ($o.on -and $k -ne $artKey) {
            if ($k -ne $script:artTry) { $script:artTry = $k; $tries = 0 }
            if ($p.Thumbnail -and $tries -lt 8) {
                $tries++
                try {
                    $st = Wait-Op ($p.Thumbnail.OpenReadAsync()) ([Windows.Storage.Streams.IRandomAccessStreamWithContentType])
                    $ns = [System.IO.WindowsRuntimeStreamExtensions]::AsStreamForRead($st)
                    $ms = [System.IO.MemoryStream]::new(); $ns.CopyTo($ms); $ns.Dispose()
                    if ($ms.Length -gt 0) { Out-Line ('{"art":"' + [Convert]::ToBase64String($ms.ToArray()) + '","key":' + (ConvertTo-Json $k) + '}'); $artKey = $k }
                }
                catch { }
            }
        }
        if ($j -ne $last) { Out-Line $j; $last = $j }
    }
    catch { Start-Sleep -Milliseconds 1500 }
    Start-Sleep -Milliseconds 700
}
