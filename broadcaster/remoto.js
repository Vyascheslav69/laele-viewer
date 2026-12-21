// Acesso remoto no processo principal: abre o laele-remoto (nativo/remoto: tela virtual, mouse, teclado e controle
// no Windows), conversa com ele por JSON em linhas e instala os drivers quando a pessoa pede.
// A página (remote.js) chama pelos ipc "remoto-*" (preload.js).
const { app, ipcMain, screen } = require('electron');
const { spawn } = require('child_process');
const fs = require('fs');
const path = require('path');

const BIN = 'laele-remoto-windows.exe';
const NATIVO_DIR = app.isPackaged ? path.join(process.resourcesPath, 'nativo') : path.join(__dirname, 'nativo', 'target', 'release');
// Drivers que o instalador traz (o CI baixa: .github/workflows/instaladores.yml). Rodando do código: broadcaster/drivers.
const DRIVERS = app.isPackaged ? path.join(process.resourcesPath, 'drivers') : path.join(__dirname, 'drivers');
const SUDOVDA = path.join(DRIVERS, 'sudovda', 'install.bat');
const VIGEMBUS = path.join(DRIVERS, 'vigembus_installer.exe');

module.exports = function setupRemoto({ getWin, fetchSources, log }) {
  let helper = null;
  let ready = null; // promessa do evento "pronto"
  let waiters = []; // { pred, resolve }

  function onEvent(ev) {
    log(ev.evento === 'aviso' ? 'aviso' : 'info', 'laele-remoto:', ev);
    for (const w of waiters.filter((w) => w.pred(ev))) {
      waiters = waiters.filter((x) => x !== w);
      w.resolve(ev);
    }
    getWin()?.webContents.send('remoto-evento', ev);
  }

  // Próximo evento que satisfaz pred, ou null depois de ms.
  const waitEvent = (pred, ms) =>
    new Promise((resolve) => {
      const w = { pred, resolve };
      waiters.push(w);
      setTimeout(() => waiters.includes(w) && ((waiters = waiters.filter((x) => x !== w)), resolve(null)), ms);
    });

  function start() {
    if (helper) return ready;
    const bin = path.join(NATIVO_DIR, BIN);
    if (!fs.existsSync(bin)) return Promise.resolve(null);
    const h = spawn(bin, [], { windowsHide: true });
    helper = h;
    ready = waitEvent((ev) => ev.evento === 'pronto', 8000);
    let buf = '';
    h.stdout.setEncoding('utf8');
    h.stdout.on('data', (d) => {
      buf += d;
      let i;
      while ((i = buf.indexOf('\n')) >= 0) {
        const line = buf.slice(0, i).trim();
        buf = buf.slice(i + 1);
        if (!line) continue;
        try {
          onEvent(JSON.parse(line));
        } catch {
          log('erro', 'laele-remoto: linha ilegível');
        }
      }
    });
    h.stderr.setEncoding('utf8');
    h.stderr.on('data', (d) => log('aviso', 'laele-remoto:', d.trim()));
    h.stdin.on('error', () => {});
    h.on('error', (e) => log('erro', 'laele-remoto não abriu:', e.message));
    h.on('close', (code) => {
      if (helper === h) helper = null;
      onEvent({ evento: 'saiu', motivo: `código ${code}` });
    });
    return ready;
  }

  function stop() {
    const h = helper;
    helper = null;
    if (!h || h.exitCode !== null) return;
    h.stdin.end('{"cmd":"parar"}\n');
    // Tirar a tela virtual e devolver a principal leva um instante.
    setTimeout(() => h.exitCode === null && h.kill(), 4000).unref();
  }

  const send = (cmd) => helper?.stdin.writable && helper.stdin.write(`${JSON.stringify(cmd)}\n`);

  async function state() {
    if (process.platform !== 'win32') return { disponivel: false };
    const ev = await start();
    return {
      disponivel: !!ev,
      tela_virtual: !!ev?.tela_virtual,
      controle: !!ev?.controle,
      instalador: { tela: fs.existsSync(SUDOVDA), controle: fs.existsSync(VIGEMBUS) },
    };
  }

  // Fonte do desktopCapturer da tela principal (depois de a tela virtual virar a principal, é ela).
  async function primarySource() {
    const list = await fetchSources();
    const primary = String(screen.getPrimaryDisplay().id);
    return (list.find((s) => s.display_id === primary) ?? list.find((s) => s.id.startsWith('screen:')))?.id ?? null;
  }

  ipcMain.handle('remoto-ligar', () => state());
  ipcMain.handle('remoto-desligar', () => stop());

  ipcMain.handle('remoto-tela', async (_, largura, altura, fps) => {
    if (!helper) return { motivo: 'só no Windows', sourceId: await primarySource() };
    const answer = waitEvent((ev) => ev.evento === 'tela' || ev.evento === 'sem-tela', 15000);
    send({ cmd: 'tela', largura, altura, fps });
    const ev = await answer;
    if (ev?.evento !== 'tela') return { motivo: ev?.motivo ?? 'o laele-remoto não respondeu', sourceId: await primarySource() };
    // O Electron demora um pouco para ver a tela nova como principal.
    for (let i = 0; i < 15; i++) {
      const d = screen.getPrimaryDisplay();
      if (Math.abs(d.size.width * d.scaleFactor - ev.largura) < 4 && Math.abs(d.size.height * d.scaleFactor - ev.altura) < 4) break;
      await new Promise((r) => setTimeout(r, 200));
    }
    return { monitor: ev.monitor, largura: ev.largura, altura: ev.altura, sourceId: await primarySource() };
  });

  ipcMain.handle('remoto-sem-tela', async () => {
    if (!send({ cmd: 'sem-tela' })) return;
    await new Promise((r) => setTimeout(r, 500));
  });

  // Entrada de quem controla: vai direto para o laele-remoto, que confere cada evento.
  ipcMain.on('remoto-entrada', (_, events) => {
    if (Array.isArray(events) && events.length <= 256) send({ cmd: 'in', e: events });
  });

  // Drivers: pedem administrador (o Windows mostra o aviso). Depois o laele-remoto abre de novo para enxergá-los.
  ipcMain.handle('remoto-instalar', async (_, which) => {
    if (process.platform !== 'win32') throw new Error('só no Windows');
    const q = (s) => `'${s.replace(/'/g, "''")}'`;
    const script =
      which === 'tela'
        ? `Start-Process -FilePath cmd.exe -ArgumentList '/c', ${q(`"${SUDOVDA}"`)} -Verb RunAs -Wait -WindowStyle Hidden`
        : which === 'controle'
          ? `Start-Process -FilePath ${q(VIGEMBUS)} -ArgumentList '/passive', '/norestart' -Verb RunAs -Wait`
          : null;
    if (!script) throw new Error('driver desconhecido');
    if (!fs.existsSync(which === 'tela' ? SUDOVDA : VIGEMBUS)) throw new Error('o instalador do driver não veio nesta versão');
    log('info', `instalando o driver: ${which}`);
    await new Promise((resolve, reject) => {
      const ps = spawn('powershell.exe', ['-NoProfile', '-NonInteractive', '-EncodedCommand', Buffer.from(`$ErrorActionPreference = 'Stop'; ${script}`, 'utf16le').toString('base64')], { windowsHide: true });
      let err = '';
      ps.stderr.on('data', (d) => (err += d));
      ps.on('error', reject);
      // Recusar o aviso de administrador termina com erro: "a operação foi cancelada pelo usuário".
      ps.on('close', (code) => (code === 0 ? resolve() : reject(new Error(/cancel/i.test(err) ? 'a permissão de administrador foi recusada' : `código ${code}`))));
    });
    stop();
    await new Promise((r) => setTimeout(r, 1500));
    return state();
  });

  return { stop };
};
