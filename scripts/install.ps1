# Run in a child scope, including when piped to Invoke-Expression.
& {
    $ErrorActionPreference = 'Stop'
    $arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    if ($arch -ne 'AMD64') { throw 'The Windows release requires x86_64.' }
    $archive = 'qpilot-x86_64-pc-windows-msvc.zip'
    $base = 'https://github.com/TaiAiAc/quiteer-pilot/releases/latest/download'
    $dest = if ($env:QPILOT_INSTALL_DIR) { $env:QPILOT_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\qpilot' }
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        foreach ($file in @('SHA256SUMS.txt', $archive)) {
            $out = Join-Path $tmp $file
            if ($env:QPILOT_RELEASE_DIR) {
                Copy-Item -LiteralPath (Join-Path $env:QPILOT_RELEASE_DIR $file) -Destination $out
            } else {
                Invoke-WebRequest -UseBasicParsing -Uri "$base/$file" -OutFile $out
            }
        }
        $pattern = '^([a-fA-F0-9]{64})\s+' + [regex]::Escape($archive) + '$'
        $entries = @(Select-String -LiteralPath (Join-Path $tmp 'SHA256SUMS.txt') -Pattern $pattern)
        $zip = Join-Path $tmp $archive
        if ($entries.Count -ne 1 -or (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $entries[0].Matches[0].Groups[1].Value) {
            throw 'qpilot SHA-256 verification failed'
        }
        Expand-Archive -LiteralPath $zip -DestinationPath $tmp
        [IO.Directory]::CreateDirectory($dest) | Out-Null
        $exe = Join-Path $dest 'qpilot.exe'
        $old = "$exe.old"
        if (Test-Path -LiteralPath $exe) {
            try { & $exe close --all *> $null } catch {}
            Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue
            try { Move-Item -LiteralPath $exe -Destination $old -Force } catch {}
        }
        Copy-Item -LiteralPath (Join-Path $tmp 'qpilot.exe') -Destination $exe -Force
        Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue
        if (-not $env:QPILOT_INSTALL_DIR) {
            $userPath = [Environment]::GetEnvironmentVariable('Path','User')
            if (($userPath -split ';') -notcontains $dest) {
                $newPath = if ($userPath) { "$dest;$userPath" } else { $dest }
                [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
            }
            if (($env:Path -split ';') -notcontains $dest) { $env:Path = "$dest;$env:Path" }
        }
        Write-Output "Installed $exe"
    } finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force
    }
}
