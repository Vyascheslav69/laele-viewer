# Roda a medição em 1080p30 e 1080p60 (2 vezes cada) com um rótulo. Uso: medir\rodar.ps1 antes
param([string]$rotulo = '', [int]$vezes = 2, [int]$segundos = 30)
Set-Location (Join-Path $PSScriptRoot '..')
$electron = '.\node_modules\electron\dist\electron.exe'
foreach ($fps in 30, 60) {
  for ($i = 1; $i -le $vezes; $i++) {
    $p = Start-Process -FilePath $electron -ArgumentList 'medir', '--res', '1080', '--fps', $fps, '--segundos', $segundos, '--rotulo', $rotulo -PassThru -Wait -WindowStyle Hidden
    "1080p$fps #$i -> saída $($p.ExitCode)"
  }
}
