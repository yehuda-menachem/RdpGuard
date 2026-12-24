param(
  [Parameter(Mandatory)][string]$OutDir,
  [string]$Exe = "$PSScriptRoot\..\target\release\rdpguard.exe",
  [string[]]$Pages = @("home", "access", "lists", "sessions", "rdp", "bans", "settings", "diag", "logs", "remote"),
  [string[]]$Langs = @("he", "en"),
  [string[]]$Themes = @("light", "dark"),
  # Physical pixels; 0 keeps the window's own size. Taller than the screen is fine: long pages render whole.
  [int]$Width = 0,
  [int]$Height = 0,
  # Extra environment for the app, e.g. @{ RDPGUARD_DEMO_BANNERS = "1" }.
  [hashtable]$Env = @{},
  # Keys pressed before each picture (see screenshot.ps1), to catch menus, dialogs and focus rings.
  [string]$Keys = "",
  [string]$Suffix = ""
)
# Before/after pictures: starts the demo once per page x language x theme and saves each window as
# <page>-<lang>-<theme><suffix>.png. One page's variants run together. Only the instances started
# here are captured and closed.
$ErrorActionPreference = "Stop"
New-Item -ItemType Directory -Force $OutDir | Out-Null
$all = @{ __COMPAT_LAYER = "RunAsInvoker"; RDPGUARD_DEMO = "1" } + $Env   # the exe asks for admin; the demo does not need it
foreach ($page in $Pages) {
  $shots = foreach ($lang in $Langs) { foreach ($theme in $Themes) {
    $vars = $all + @{ RDPGUARD_PAGE = $page; RDPGUARD_DEMO_LANG = $lang; RDPGUARD_THEME = $theme }
    foreach ($k in $vars.Keys) { Set-Item "env:$k" $vars[$k] }
    try { @{ Proc = Start-Process $Exe -PassThru; Out = "$OutDir\$page-$lang-$theme$Suffix.png" } }
    finally { foreach ($k in $vars.Keys) { Remove-Item "env:$k" -ErrorAction SilentlyContinue } }
  } }
  try {
    Start-Sleep -Milliseconds 2500
    foreach ($s in $shots) { & "$PSScriptRoot\screenshot.ps1" -Id $s.Proc.Id -Out $s.Out -Width $Width -Height $Height -Park -Keys $Keys }
  } finally { $shots | ForEach-Object { Stop-Process -Id $_.Proc.Id -Force -ErrorAction SilentlyContinue } }
}
