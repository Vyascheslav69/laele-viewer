@echo off
chcp 65001 >nul
rem Renova o certificado do DOMINIO de server\.env (vale 90 dias). A operadora bloqueia as portas 80 e 443, então a
rem Let's Encrypt confere o domínio por um registro TXT no DNS:
rem   1. rode este arquivo: ele mostra o "TXT value" novo;
rem   2. no DNS do domínio, troque o valor do registro TXT _acme-challenge do subdomínio por esse;
rem   3. rode este arquivo de novo: o certificado é renovado. Depois reinicie o Caddy (feche a janela e rode testar-servidor.bat).
set "DOMINIO="
for /f "usebackq tokens=1,* delims==" %%a in ("server\.env") do if "%%a"=="DOMINIO" set "DOMINIO=%%b"
if not defined DOMINIO (
  echo Falta a linha DOMINIO=seu.dominio em server\.env.
  pause
  exit /b 1
)
set "BASH=%ProgramFiles%\Git\bin\bash.exe"
if not exist "%BASH%" (echo Não achei o Git Bash em "%BASH%". & pause & exit /b 1)
"%BASH%" -lc "cd ~/acme-src && ./acme.sh --home ~/.acme.sh --server letsencrypt --renew -d %DOMINIO% --ecc --yes-I-know-dns-manual-mode-enough-go-ahead-please 2>&1 | grep -E 'TXT value|Domain:|Your cert is in|Skip|Error|error'"
pause
