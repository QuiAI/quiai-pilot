# Run in a child scope, including when piped to Invoke-Expression.
& {
    $ErrorActionPreference = 'Stop'
    $arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    if ($arch -ne 'AMD64') { throw 'The Windows release requires x86_64.' }
    $archive = 'qpilot-x86_64-pc-windows-msvc.zip'
    # Keep the manifest and archive on the same release if Latest changes.
    $tag = $env:QPILOT_RELEASE_TAG
    if (-not $env:QPILOT_RELEASE_DIR) {
        if (-not $tag) {
            $tag = (Invoke-RestMethod -Uri 'https://api.github.com/repos/TaiAiAc/quiteer-pilot/releases/latest' -TimeoutSec 30).tag_name
        }
        if ($tag -cnotmatch '^v?[0-9]+\.[0-9]+\.[0-9]+$') { throw 'Invalid release tag' }
        $base = "https://github.com/TaiAiAc/quiteer-pilot/releases/download/$tag"
    }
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
        $candidate = Join-Path $tmp 'qpilot.exe'
        if ($tag) {
            $banner = & $candidate --version
            if ($LASTEXITCODE -ne 0 -or $banner -ne "quiteer-pilot $($tag.TrimStart('v'))") {
                throw "qpilot version does not match $tag"
            }
        }
        [IO.Directory]::CreateDirectory($dest) | Out-Null
        $exe = Join-Path $dest 'qpilot.exe'
        $staged = "$exe.$([guid]::NewGuid()).tmp"
        $old = "$staged.old"
        try {
            Copy-Item -LiteralPath $candidate -Destination $staged
            if (Test-Path -LiteralPath $exe) {
                try { & $exe close --all *> $null } catch {}
                Move-Item -LiteralPath $exe -Destination $old
            }
            try {
                Move-Item -LiteralPath $staged -Destination $exe
            } catch {
                if (Test-Path -LiteralPath $old) { Move-Item -LiteralPath $old -Destination $exe }
                throw
            }
            Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue
        } finally {
            Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue
        }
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
