# What ghh needs of a new Windows to be tried there: a way in without the
# screen (OpenSSH, by the key of the host only) and Git for Windows.
$ErrorActionPreference = 'Continue'
# With its progress bar a download takes many times as long.
$ProgressPreference = 'SilentlyContinue'

Add-WindowsCapability -Online -Name OpenSSH.Server~~~~0.0.1.0
Set-Service sshd -StartupType Automatic
# The first start makes C:\ProgramData\ssh.
Start-Service sshd
# The user is an administrator: for those sshd reads this file, and only
# when nobody else may write it.
Copy-Item C:\OEM\authorized_keys C:\ProgramData\ssh\administrators_authorized_keys
icacls C:\ProgramData\ssh\administrators_authorized_keys /inheritance:r /grant 'Administrators:F' /grant 'SYSTEM:F'
# By the key alone: sshd takes the password of the user too until told
# otherwise. First in the file, before the `Match` block it ends with.
$config = 'C:\ProgramData\ssh\sshd_config'
Set-Content $config (@('PasswordAuthentication no', 'KbdInteractiveAuthentication no') + (Get-Content $config))
Restart-Service sshd
if (-not (Get-NetFirewallRule -Name sshd -ErrorAction SilentlyContinue)) {
    New-NetFirewallRule -Name sshd -DisplayName 'OpenSSH Server' -Enabled True -Direction Inbound -Protocol TCP -Action Allow -LocalPort 22
}

# The newest Git for Windows, with the answers its installer has ready:
# among them `core.autocrlf = true`, which is what ghh has to live with.
$release = Invoke-RestMethod https://api.github.com/repos/git-for-windows/git/releases/latest
$asset = $release.assets | Where-Object { $_.name -match '^Git-.*-64-bit\.exe$' } | Select-Object -First 1
Invoke-WebRequest $asset.browser_download_url -OutFile "$env:TEMP\git-setup.exe"
Start-Process "$env:TEMP\git-setup.exe" -ArgumentList '/VERYSILENT', '/NORESTART' -Wait
Write-Output "done: $($asset.name)"
# sshd hands its own PATH to every session: started again, it knows git.
Restart-Service sshd
