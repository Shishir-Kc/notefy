# Installs (or updates) Notefy for the current user. No administrator rights needed.
#   irm https://notefy.shishirkhatri.com.np/install.ps1 | iex
& {
	$ErrorActionPreference = 'Stop'
	$ProgressPreference = 'SilentlyContinue' # the progress bar makes downloads very slow
	[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

	# where the release files are: an address or a folder (Notefy's own update uses one)
	$files = if ($env:NOTEFY_FILES) { $env:NOTEFY_FILES } else { 'https://github.com/Shishir-Kc/notefy/releases/latest/download' }
	$archive = 'notefy-windows-x86_64.zip'
	if (-not [Environment]::Is64BitOperatingSystem) { throw 'Notefy needs 64-bit Windows.' }
	$dir = Join-Path $env:LOCALAPPDATA 'Programs\Notefy'
	$tmp = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid())
	New-Item -ItemType Directory $tmp | Out-Null
	try {
		Write-Host 'Downloading Notefy...'
		foreach ($name in $archive, 'SHA256SUMS') {
			if (Test-Path -LiteralPath $files -PathType Container) { Copy-Item -LiteralPath (Join-Path $files $name) "$tmp\$name" }
			else { Invoke-WebRequest "$files/$name" -OutFile "$tmp\$name" -UseBasicParsing }
		}
		$line = Get-Content "$tmp\SHA256SUMS" | Where-Object { $_ -like "* $archive" }
		$hash = (Get-FileHash "$tmp\$archive" -Algorithm SHA256).Hash
		if (-not $line -or ($line -split ' ')[0] -ne $hash) { throw 'The download is damaged (checksum mismatch), try again.' }
		Expand-Archive "$tmp\$archive" "$tmp\out"

		New-Item -ItemType Directory $dir -Force | Out-Null
		Remove-Item "$dir\*.old" -Force -ErrorAction SilentlyContinue
		Copy-Item "$tmp\out\logo.ico" $dir -Force
		Copy-Item "$tmp\out\notefy.exe" "$dir\notefy.new" -Force
		# a running exe can't be overwritten, but it can be renamed
		$old = "$dir\$([Guid]::NewGuid()).old"
		if (Test-Path "$dir\notefy.exe") { Move-Item "$dir\notefy.exe" $old }
		try { Move-Item "$dir\notefy.new" "$dir\notefy.exe" } catch {
			if (Test-Path $old) { Move-Item $old "$dir\notefy.exe" }
			throw
		}

		$menu = [Environment]::GetFolderPath('Programs')
		$link = (New-Object -ComObject WScript.Shell).CreateShortcut("$menu\Notefy.lnk")
		$link.TargetPath = "$dir\notefy.exe"
		$link.WorkingDirectory = $env:USERPROFILE
		$link.IconLocation = "$dir\logo.ico"
		$link.Save()

		if (-not (Test-Path "$env:SystemRoot\System32\vcruntime140_1.dll")) {
			Write-Warning 'Notefy also needs the Microsoft Visual C++ runtime: https://aka.ms/vs/17/release/vc_redist.x64.exe'
		}
		Write-Host 'Notefy is installed. Start it from the Start menu.'
	} finally {
		Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
	}
}
