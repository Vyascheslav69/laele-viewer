// Acesso remoto: o botão ao lado do "Sobre" liga um modo em que outro computador, pelo site (/acesso), vê a tela
// deste PC e controla mouse, teclado e controle. O relay dá um código de 9 números; quem digita o código no site
// conecta (um por vez). No Windows, com o driver de tela virtual, o PC ganha uma tela do tamanho de quem conecta
// (vira a principal enquanto durar) e é ela que vai no vídeo; sem o driver, vai o monitor principal.
// Usa a mesma captura e codificação da transmissão (renderer.js: startMedia/stopMedia), com `ws` apontando para o
// acesso remoto. Mouse e teclado vão para o processo principal (remoto.js), que os aplica pelo laele-remoto.
const remoteBtn = $('remote');
const remoteView = $('remote-view');

let remoteSock = null; // conexão com o relay enquanto o modo está ligado
let remoteCode = '';
let remoteSession = null; // { modo, largura, altura, fps } de quem está controlando
let remoteRetry = null;
let remoteSaved = null; // fonte escolhida na transmissão, devolvida ao sair
let remoteQueue = Promise.resolve(); // trocas (conectou, saiu, redimensionou) uma de cada vez
const remoteOn = () => !!remoteSock || !!remoteRetry;

// Uma coisa de cada vez: quem controla pode conectar e sair rápido.
const remoteDo = (fn) =>
  (remoteQueue = remoteQueue.then(fn).catch((e) => {
    log('erro', 'acesso remoto:', e.stack ?? e.message);
    setRemote('error', `Algo deu errado no acesso remoto: ${ipcError(e)}`);
  }));

/* ---------- tela do modo ---------- */

function setRemote(state, text) {
  if (remoteView.dataset.state !== state || state === 'error') log(state === 'error' ? 'erro' : 'info', `acesso remoto ${state}: ${text}`);
  remoteView.dataset.state = state;
  $('remote-status').textContent = text;
  $('remote-new').disabled = !remoteSock;
}

// Código fixo: guardado neste PC e pedido ao servidor toda vez que o acesso remoto liga (Novo código troca ele).
const fixedCode = () => localStorage.getItem('codigo-fixo');
const rollFixed = () => String(crypto.getRandomValues(new Uint32Array(1))[0] % 1_000_000_000).padStart(9, '0');
function syncFixed() {
  const on = !!fixedCode();
  $('remote-fixed').checked = on;
  $('remote-code-note').textContent = on ? 'Ele fica o mesmo sempre que o acesso remoto liga.' : 'Ele muda toda vez que o acesso remoto liga.';
}
$('remote-fixed').onchange = () => {
  if ($('remote-fixed').checked) localStorage.setItem('codigo-fixo', remoteCode || rollFixed());
  else localStorage.removeItem('codigo-fixo');
  syncFixed();
};
syncFixed();

const showCode = (code) => ($('remote-code').textContent = code ? code.replace(/(\d{3})(?=\d)/g, '$1 ') : '--- --- ---');
const accessUrl = () => `${settings().server}/acesso`;

function showRemoteView() {
  setupForm.hidden = true;
  app.hidden = true;
  remoteView.hidden = false;
  $('remote-link').textContent = accessUrl().replace(/^https?:\/\//, '');
}
function hideRemoteView() {
  remoteView.hidden = true;
  if (setupForm.hidden) app.hidden = false;
}

// O botão só aparece com o app configurado (fora da tela de endereço e senha).
const baseShowApp = showApp;
showApp = (...a) => {
  remoteBtn.hidden = false;
  baseShowApp(...a);
  if (!remoteView.hidden) showRemoteView();
};
const baseShowSetup = showSetup;
showSetup = (...a) => {
  if (remoteOn()) remoteDisable();
  remoteBtn.hidden = true;
  remoteView.hidden = true;
  baseShowSetup(...a);
};
remoteBtn.hidden = !setupForm.hidden;

remoteBtn.onclick = () => {
  if (!remoteOn()) return remoteEnable();
  if (remoteView.hidden) return showRemoteView();
  remoteDisable();
};
$('remote-off').onclick = () => remoteDisable();
$('remote-new').onclick = () => remoteSock?.readyState === WebSocket.OPEN && remoteSock.send(JSON.stringify({ type: 'novo-codigo', ...(fixedCode() && { code: rollFixed() }) }));

async function copyText(el, text) {
  const shown = el.textContent;
  try {
    await navigator.clipboard.writeText(text);
    el.textContent = 'Copiado!';
    setTimeout(() => el.textContent === 'Copiado!' && (el.textContent = shown), 1200);
  } catch (e) {
    log('erro', `não copiou: ${e.message}`);
  }
}
$('remote-code').onclick = () => remoteCode && copyText($('remote-code'), remoteCode);
// O endereço copiado já leva o código: quem abrir só escolhe o modo.
$('remote-link').onclick = () => copyText($('remote-link'), remoteCode ? `${accessUrl()}?codigo=${remoteCode}` : accessUrl());

/* ---------- drivers (Windows) ---------- */

let remoteDrivers = null;
function renderDrivers(d) {
  remoteDrivers = d;
  $('remote-drivers').hidden = !d?.disponivel;
  if (!d?.disponivel) return;
  for (const [id, ok, has] of [['drv-tela', d.tela_virtual, d.instalador?.tela], ['drv-controle', d.controle, d.instalador?.controle]]) {
    const el = $(id);
    el.dataset.ok = !!ok;
    el.querySelector('.drv-state').textContent = ok ? 'instalado' : has ? 'não instalado' : 'não instalado (o instalador não veio nesta versão)';
    el.querySelector('button').hidden = ok || !has;
  }
}
for (const b of document.querySelectorAll('[data-instalar]')) {
  b.onclick = async () => {
    b.disabled = true;
    const label = b.textContent;
    b.textContent = 'Instalando… (aceite a permissão de administrador)';
    try {
      renderDrivers(await window.capture.remoteInstall(b.dataset.instalar));
    } catch (e) {
      log('erro', 'instalar driver:', ipcError(e));
      b.closest('.drv').querySelector('.drv-state').textContent = `não instalou: ${ipcError(e)}`;
    } finally {
      b.disabled = false;
      b.textContent = label;
    }
  };
}

/* ---------- ligar e desligar ---------- */

async function remoteEnable() {
  if (ws) stop(); // transmissão e acesso remoto não andam juntos
  remoteBtn.setAttribute('aria-pressed', 'true');
  showRemoteView();
  showCode('');
  setRemote('starting', 'Ligando…');
  renderDrivers(await window.capture.remoteStart().catch((e) => (log('aviso', 'laele-remoto:', ipcError(e)), null)));
  await remoteConnect();
}

async function remoteConnect() {
  clearTimeout(remoteRetry);
  remoteRetry = null;
  let sock;
  try {
    sock = await connect(settings().name, '/ws/remote/host', fixedCode() ? { code: fixedCode() } : {});
  } catch (err) {
    const msg = err.message;
    log('erro', 'acesso remoto: não conectou ao servidor:', msg);
    if (['senha', 'bloqueado', 'sessao'].includes(msg)) {
      remoteDisable();
      return startError(msg, settings().name);
    }
    const texts = {
      conta: 'O acesso remoto já está ligado em outro PC com a sua conta. Desligue lá e tente de novo.',
      limite: 'Muitas tentativas seguidas. Espere alguns minutos e tente de novo.',
      discord: 'Sua conta do Discord não está em nenhum servidor do bot (ou o bot está fora do ar).',
      servidor: SERVER_DOWN,
    };
    setRemote('error', texts[msg] ?? `Não deu para ligar o acesso remoto: ${msg}`);
    // Servidor fora do ar: tenta de novo sozinho.
    if (msg === 'servidor') remoteRetry = setTimeout(remoteConnect, 5000);
    else window.capture.remoteStop();
    if (!remoteRetry) remoteBtn.setAttribute('aria-pressed', 'false');
    return;
  }
  if (remoteBtn.getAttribute('aria-pressed') !== 'true') return sock.close(); // desligou enquanto conectava
  remoteSock = sock;
  remoteCode = sock.code;
  if (fixedCode() && fixedCode() !== remoteCode) {
    // outro PC já usava esse código (raríssimo): este vira o fixo
    log('aviso', 'acesso remoto: código fixo ocupado, trocado por outro');
    localStorage.setItem('codigo-fixo', remoteCode);
  }
  showCode(remoteCode);
  setRemote('waiting', 'Esperando alguém conectar…');
  sock.onmessage = (e) => onRemoteMessage(e.data);
  sock.onclose = (e) => {
    if (remoteSock !== sock) return;
    log('erro', `acesso remoto: conexão com o servidor caiu (código ${e.code})`);
    remoteSock = null;
    remoteDo(remoteEnd);
    showCode('');
    setRemote('error', `A conexão com o servidor caiu. Tentando de novo${fixedCode() ? '…' : ' (o código vai mudar)…'}`);
    remoteRetry = setTimeout(remoteConnect, 3000);
  };
}

function remoteDisable() {
  clearTimeout(remoteRetry);
  remoteRetry = null;
  const sock = remoteSock;
  remoteSock = null;
  remoteBtn.setAttribute('aria-pressed', 'false');
  remoteDo(async () => {
    await remoteEnd();
    sock?.close();
    await window.capture.remoteStop();
  });
  remoteCode = '';
  showCode('');
  setRemote('off', 'Desligado');
  hideRemoteView();
}

/* ---------- quem controla ---------- */

const sendRemote = (msg) => remoteSock?.readyState === WebSocket.OPEN && remoteSock.send(JSON.stringify(msg));
const tellClient = (texto) => sendRemote({ type: 'aviso', texto });

function onRemoteMessage(data) {
  let msg;
  try {
    msg = JSON.parse(data);
  } catch {
    return;
  }
  // Entrada vai direto (sem fila): é o caminho que mais pesa no atraso.
  if (msg.type === 'in') return remoteSession && Array.isArray(msg.e) && window.capture.remoteInput(msg.e);
  if (msg.type === 'chave') return void (forceKey = true);
  if (msg.type === 'cliente') return remoteDo(() => remoteBegin(msg));
  if (msg.type === 'cliente-saiu') return remoteDo(remoteEnd);
  if (msg.type === 'tela') return remoteDo(() => remoteResize(msg));
  if (msg.type === 'codigo') {
    remoteCode = msg.code;
    if (fixedCode()) localStorage.setItem('codigo-fixo', remoteCode);
    showCode(remoteCode);
  }
}

const modeName = (modo) => (modo === 'jogo' ? 'modo jogos' : 'uso normal');

// Tela virtual do tamanho de quem conecta (ou o monitor principal, sem o driver).
async function remoteScreen(largura, altura, fps) {
  const tela = await window.capture.remoteScreen(largura, altura, fps);
  if (!tela.monitor && remoteDrivers?.disponivel) tellClient(`Sem tela virtual neste PC (${tela.motivo}): você está vendo o monitor principal.`);
  return tela;
}

// Taxa de bits: no modo jogo 12 Mbps em 1080p60 (movimento rápido pede mais); no normal 6 Mbps em 30 fps, que
// sobra para texto nítido. Proporcional à área, com um piso para telas pequenas.
function remoteQuality(modo, tela) {
  const area = (tela.largura ?? 1920) * (tela.altura ?? 1080);
  const base = modo === 'jogo' ? 12_000_000 : 6_000_000;
  return {
    quality: { res: '1080', fps: modo === 'jogo' ? 60 : 30 },
    bitrate: Math.round(base * Math.min(1, Math.max(0.4, area / (1920 * 1080)))),
    monitor: tela.monitor ?? null,
    // No modo jogo o jogo desenha o próprio cursor (e o do Windows aparece nos menus); no normal quem controla vê o dele.
    cursor: modo === 'jogo',
  };
}

async function remoteBegin({ modo, largura, altura, fps }) {
  if (!remoteSock) return;
  if (remoteSession) await remoteEnd();
  remoteSession = { modo, largura, altura, fps };
  setRemote('connecting', `Alguém conectou (${modeName(modo)}). Preparando a tela…`);
  const tela = await remoteScreen(largura, altura, fps);
  if (remoteSession?.modo !== modo) return; // saiu enquanto preparava
  remoteSaved ??= selectedId;
  if (tela.sourceId) selectedId = tela.sourceId;
  remoteMedia = {
    ...remoteQuality(modo, tela),
    onLive: (height, liveFps) => {
      const s = remoteSession;
      if (s) setRemote('connected', `Conectado · ${modeName(s.modo)} · ${height}p ${liveFps} fps`);
      $('remote-session').hidden = !s;
      $('remote-who').textContent = s ? `Alguém está controlando este PC (${modeName(s.modo)}).` : '';
    },
    onFail: (text) => {
      log('erro', 'acesso remoto: vídeo parou:', text);
      tellClient(`O vídeo parou no PC: ${text}`);
      remoteDo(async () => {
        if (!remoteSession) return;
        stopMedia();
        await startMedia(false);
      });
    },
    onNativeLost: () => liveChange(() => applyVideo(true)),
  };
  ws = remoteSock;
  await startMedia(false);
}

async function remoteEnd() {
  const had = remoteSession;
  remoteSession = null;
  $('remote-session').hidden = true;
  if (remoteMedia) {
    stopMedia();
    remoteMedia = null;
  }
  if (ws === remoteSock || !remoteSock) ws = null;
  if (remoteSaved !== null) {
    selectedId = remoteSaved;
    remoteSaved = null;
  }
  if (had) {
    window.capture.remoteInput([{ t: 'solta' }]);
    await window.capture.remoteNoScreen();
  }
  if (remoteSock) setRemote('waiting', 'Esperando alguém conectar…');
}

// Modo normal: a janela de quem controla mudou de tamanho; a tela virtual acompanha.
async function remoteResize({ largura, altura }) {
  const s = remoteSession;
  if (!s || s.modo !== 'normal' || !Number.isInteger(largura) || !Number.isInteger(altura)) return;
  if (largura === s.largura && altura === s.altura) return;
  Object.assign(s, { largura, altura });
  stopMedia();
  const tela = await remoteScreen(largura, altura, s.fps);
  if (remoteSession !== s) return;
  if (tela.sourceId) selectedId = tela.sourceId;
  Object.assign(remoteMedia, remoteQuality(s.modo, tela));
  await startMedia(false);
}

// Avisos do laele-remoto (driver de controle faltando, tela virtual que não ficou principal…).
window.capture.onRemoteEvent((ev) => {
  if (ev.evento === 'aviso') {
    log('aviso', 'laele-remoto:', ev.mensagem);
    if (ev.sem_controle) tellClient('O controle não funciona neste PC: falta instalar o driver de controle no laele viewer.');
  }
  if (ev.evento === 'saiu' && remoteOn()) log('erro', `laele-remoto saiu (${ev.motivo})`);
});
