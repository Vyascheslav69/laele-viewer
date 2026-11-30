@echo off
chcp 65001 >nul
rem Servidor no PC com endereço fixo (https://<DOMINIO>:8443, DOMINIO em server\.env), sem túnel: o relay serve a atividade e o
rem Caddy recebe o endereço público com HTTPS (Caddyfile). Precisa da porta 8443 do roteador apontando para este PC,
rem do certificado do acme.sh (renovar-certificado.bat) e
rem do registro A do domínio com o IP desta internet. Cada um numa janela; para desligar, feche as janelas.
cd /d "%~dp0"
set "DOMINIO="
for /f "usebackq tokens=1,* delims==" %%a in ("server\.env") do if "%%a"=="DOMINIO" set "DOMINIO=%%b"
if not defined DOMINIO (
  echo Falta a linha DOMINIO=seu.dominio em server\.env.
  pause
  exit /b 1
)

rem A operadora pode trocar o IP quando o roteador reinicia: avisa se o DNS ficou desatualizado.
powershell -NoProfile -Command "try { $ip = Invoke-RestMethod https://api.ipify.org -TimeoutSec 5 } catch { exit }; $dns = @(Resolve-DnsName %DOMINIO% -Type A -DnsOnly -ErrorAction SilentlyContinue | ForEach-Object IPAddress); if ($dns -notcontains $ip) { Write-Host ''; Write-Host ('ATENÇÃO: o IP desta internet é ' + $ip + ', mas %DOMINIO% aponta para ' + ($(if ($dns) { $dns -join ', ' } else { 'nada' })) + '.') -ForegroundColor Yellow; Write-Host 'Atualize o registro A de %DOMINIO% no DNS do domínio.' -ForegroundColor Yellow; Write-Host '' }"

echo Compilando a atividade...
pushd activity
call npx vite build || (popd & echo A compilação falhou. & pause & exit /b 1)
popd

rem TUNEL=nao: o IP de quem acessa vem só do Caddy (X-Forwarded-For).
netstat -ano | findstr ":8787 " | findstr LISTENING >nul && (echo Relay já está rodando: feche a janela dele e rode este arquivo de novo para servir a atividade.) || start "laele - relay" cmd /k "cd /d server && set STATIC_DIR=%~dp0activity\dist&& set TUNEL=nao&& npm start"

tasklist /fi "imagename eq caddy.exe" | findstr /i caddy >nul && (echo Caddy já está rodando.) || start "laele - caddy (https)" cmd /k "caddy run --config Caddyfile --adapter caddyfile"

echo.
echo Pronto. Endereço: https://%DOMINIO%:8443
timeout /t 5 >nul
