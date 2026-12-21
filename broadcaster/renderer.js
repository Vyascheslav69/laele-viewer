const $ = (id) => document.getElementById(id);
const setupForm = $('setup');
const app = $('app');
const statusEl = $('status');
const sourcesEl = $('sources');
const toggleBtn = $('toggle');

// Protocolo com o relay (server/relay.js): [tipo u8][timestamp float64 LE µs][dados]
const VIDEO_KEY = 0;
const VIDEO_DELTA = 1;
const AUDIO = 2;
// Qualidade: altura escolhida -> largura máxima (16:9) e taxa de bits a 30 fps (60 fps usa 1,5x).
const MAX_WIDTH = { 1080: 1920, 720: 1280, 480: 854 };
const BITRATE = { 1080: 4_000_000, 720: 2_500_000, 480: 1_200_000 };

let ws = null;
let selectedId = null;
let captured = null;
let lastFrame = null;
let pump = null;
let encodeFresh = null; // chamado a cada quadro novo da captura (definido em goLive)
let videoEncoder = null;
let audioEncoder = null;
let audioQueue = [];
let audioTime = 0; // amostras (por canal) já enviadas
let audioConfig;
let audioInfo = {};
let startedAt = 0;
// Acesso remoto em andamento (remote.js): qualidade, monitor da tela virtual e o que fazer ao vivo/em erro.
let remoteMedia = null;

/* ---------- dados salvos ---------- */

// Endereço e senha ficam salvos no app (nada embutido no instalador): digita uma vez só.
const settings = () => ({
  server: localStorage.getItem('server') ?? '',
  password: localStorage.getItem('password') ?? '',
  name: localStorage.getItem('name') ?? '', // só em relay de teste, sem login do Discord
  session: localStorage.getItem('session') ?? '', // login do Discord, assinado pelo relay
});
let askName = !!settings().name && !settings().session; // relay de teste sem login do Discord: nome digitado
let me = null; // { name } da conta do Discord vinculada
const SERVER_DOWN = 'Não consegui falar com o servidor. Confira o endereço e se ele está ligado.';

// Erro de um ipcRenderer.invoke sem o prefixo "Error invoking remote method …".
const ipcError = (e) => e.message.replace(/^Error invoking remote method '[^']+': (Error: )?/, '');

function showSetup(error = '') {
  const s = settings();
  $('server').value = s.server;
  $('password').value = s.password;
  $('name').value = s.name;
  $('name-field').hidden = !askName;
  $('setup-submit').textContent = askName || s.session ? 'Salvar' : 'Entrar com o Discord';
  $('setup-error').textContent = error;
  app.hidden = true;
  setupForm.hidden = false;
  $(!s.server ? 'server' : askName && !s.name ? 'name' : 'password').focus();
}

function showApp() {
  const s = settings();
  $('who').textContent = s.session ? me?.name ?? '' : s.name;
  $('unlink').hidden = !s.session;
  setupForm.hidden = true;
  app.hidden = false;
  loadSources();
  refreshMe();
  // Mac: sem a permissão "Gravação de Tela" as telas aparecem pretas e nada é capturado.
  window.capture.screenAccess().then((status) => {
    if (status === 'denied' || status === 'restricted') {
      setState('error', 'Libere o laele viewer em Ajustes do Sistema → Privacidade e Segurança → Gravação de Tela e abra o app de novo.');
    }
  });
}

setupForm.onsubmit = async (e) => {
  e.preventDefault();
  const submit = $('setup-submit');
  submit.disabled = true;
  const server = $('server').value.trim().replace(/\/+$/, '');
  localStorage.setItem('server', server);
  localStorage.setItem('password', $('password').value);
  try {
    const { discord, clientId } = await window.capture.serverInfo(server);
    if (!discord) {
      const name = $('name').value.trim();
      if (!askName || !name || !$('password').value) {
        askName = true;
        return showSetup('Este servidor de teste não tem login do Discord: escreva seu nome e a senha.');
      }
      localStorage.setItem('name', name);
      localStorage.removeItem('session');
      return showApp();
    }
    askName = false;
    if (settings().session) return showApp();
    if (!clientId) throw new Error('bot-fora'); // bot ainda conectando ou caído
    $('setup-error').textContent = 'Clique em "Autorizar" na janela que abriu no Discord…';
    localStorage.setItem('session', await window.capture.discordLogin(server, clientId));
    me = null;
    showApp();
  } catch (error) {
    const msg = ipcError(error);
    const texts = {
      servidor: SERVER_DOWN,
      'discord-fechado': 'Abra o Discord neste PC (o app do Discord, não o site) e tente de novo.',
      'discord-admin': 'O Discord está aberto como administrador e o Windows bloqueia a conexão. Feche o Discord e abra de novo normalmente (sem "Executar como administrador").',
      recusado: 'A autorização foi recusada no Discord.',
      'bot-fora': 'O bot do Discord está fora do ar no servidor. Tente de novo em instantes.',
    };
    $('setup-error').textContent = texts[msg] ?? `Não deu para vincular: ${msg}`;
  } finally {
    submit.disabled = false;
  }
};

$('edit').onclick = () => showSetup();
$('unlink').onclick = () => {
  localStorage.removeItem('session');
  me = null;
  showSetup();
};
$('logs').onclick = () => window.capture.openLogs();

// Vai para o arquivo de log (erros do console da página já são registrados pelo processo principal).
const log = (level, ...parts) => window.capture.log(level, parts.join(' '));

/* ---------- conta do Discord: nome no servidor ---------- */

async function refreshMe() {
  const { server, session } = settings();
  if (!session) return;
  try {
    me = await window.capture.me(server, session);
    $('who').textContent = me.name;
  } catch (e) {
    const code = ipcError(e);
    if (code === 'sessao') {
      localStorage.removeItem('session');
      return showSetup('Vincule sua conta do Discord de novo.');
    }
    // Fora dos servidores do bot ou bot fora do ar: o erro aparece ao transmitir.
    if (code !== 'discord') log('aviso', 'não consegui ver a conta do Discord:', code);
  }
}

// O apelido pode mudar no servidor: confere a cada 5 s com a janela em primeiro plano.
setInterval(() => !app.hidden && document.hasFocus() && refreshMe(), 5000);

/* ---------- fontes ---------- */

let loadingSources = false;
const sourceLabel = (s) => (s.minimized ? `${s.name} (minimizada)` : s.name);
const setThumb = (img, thumb) => (thumb ? (img.src = thumb) : img.removeAttribute('src'));

async function loadSources() {
  if (loadingSources) return;
  loadingSources = true;
  let sources;
  try {
    sources = await window.capture.listSources();
  } finally {
    loadingSources = false;
  }
  if (!sources.some((s) => s.id === selectedId)) selectedId = sources[0]?.id ?? null;
  // Mesma lista: só renova miniaturas e nomes (sem recriar os botões, o foco do teclado não se perde).
  const buttons = [...sourcesEl.children];
  if (buttons.length === sources.length && buttons.every((b, i) => b.dataset.id === sources[i].id)) {
    sources.forEach((s, i) => {
      buttons[i].title = s.name;
      setThumb(buttons[i].querySelector('img'), s.thumb);
      buttons[i].querySelector('span').textContent = sourceLabel(s);
      buttons[i].setAttribute('aria-checked', s.id === selectedId);
    });
    return;
  }
  sourcesEl.replaceChildren(
    ...sources.map((s) => {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'source';
      b.setAttribute('role', 'radio');
      b.setAttribute('aria-checked', s.id === selectedId);
      b.dataset.id = s.id;
      b.disabled = app.dataset.state === 'connecting';
      b.title = s.name;
      const img = new Image();
      setThumb(img, s.thumb);
      img.alt = '';
      const label = document.createElement('span');
      label.textContent = sourceLabel(s);
      b.append(img, label);
      b.onclick = () => {
        if (s.id === selectedId) return;
        selectedId = s.id;
        sourcesEl.querySelectorAll('.source').forEach((el) => el.setAttribute('aria-checked', el === b));
        // Ao vivo: troca a captura sem derrubar a conexão.
        liveChange(() => applyVideo(true));
      };
      return b;
    })
  );
}

// Lista viva: atualiza a cada 1 s, só com a janela em primeiro plano.
setInterval(() => !app.hidden && document.hasFocus() && loadSources(), 1000);

// Linux com Wayland: a lista não é automática; o botão abre o seletor do sistema e a escolha vira a lista.
const pickBtn = $('pick');
window.capture.sourcePicker().then((sim) => (pickBtn.hidden = !sim));
pickBtn.onclick = async () => {
  pickBtn.disabled = true;
  let escolheu;
  try {
    escolheu = await window.capture.pickSource();
  } finally {
    pickBtn.disabled = app.dataset.state === 'connecting';
  }
  if (!escolheu) return;
  while (loadingSources) await new Promise((r) => setTimeout(r, 50));
  const antes = selectedId;
  await loadSources();
  if (selectedId !== antes) liveChange(() => applyVideo(true)); // ao vivo: troca sem derrubar
};

/* ---------- qualidade ---------- */

// No acesso remoto (remote.js) quem manda na qualidade é o modo escolhido por quem controla.
const quality = () => remoteMedia?.quality ?? { res: localStorage.getItem('res') ?? '1080', fps: Number(localStorage.getItem('fps') ?? 30) };
const bitrateFor = (res, fps) => remoteMedia?.bitrate ?? BITRATE[res] * (fps === 60 ? 1.5 : 1);

function renderQuality() {
  const q = quality();
  for (const [id, value] of [['res', q.res], ['fps', String(q.fps)]]) {
    $(id).querySelectorAll('button').forEach((b) => b.setAttribute('aria-checked', b.dataset.value === value));
  }
}

for (const id of ['res', 'fps']) {
  $(id).querySelectorAll('button').forEach((b) => {
    b.onclick = () => {
      localStorage.setItem(id, b.dataset.value);
      renderQuality();
      liveChange(() => applyVideo(false));
    };
  });
}
renderQuality();

/* ---------- estado ---------- */

// Bipe curto ao ligar (sobe) e ao desligar (desce) a transmissão, sem arquivo de som.
// Toca só com a captura de som desligada: ela exclui o Discord e não consegue excluir o app junto.
// Contexto só durante o bipe: um AudioContext aberto mantém o serviço de áudio do Chromium rodando (~60 MB).
function beep(up) {
  const beepCtx = new AudioContext();
  const t = beepCtx.currentTime;
  const osc = beepCtx.createOscillator();
  const gain = beepCtx.createGain();
  osc.frequency.setValueAtTime(up ? 660 : 880, t);
  osc.frequency.setValueAtTime(up ? 880 : 660, t + 0.09);
  gain.gain.setValueAtTime(0.0001, t);
  gain.gain.exponentialRampToValueAtTime(0.2, t + 0.01);
  gain.gain.exponentialRampToValueAtTime(0.0001, t + 0.2);
  osc.connect(gain).connect(beepCtx.destination);
  osc.onended = () => beepCtx.close();
  osc.start(t);
  osc.stop(t + 0.21);
}

function setState(state, text) {
  const prev = app.dataset.state;
  if (state !== prev || state === 'error') log(state === 'error' ? 'erro' : 'info', `${state}: ${text}`);
  if (prev === 'live' && state !== 'live') beep(false); // stop() já desligou a captura de som
  app.dataset.state = state;
  statusEl.textContent = text;
  $('viewers').hidden = state !== 'live';
  if (state !== 'live') $('room').hidden = true;
  const busy = state === 'connecting' || state === 'live';
  $('edit').disabled = busy;
  // Ao vivo dá para trocar tela e qualidade; só durante a conexão fica travado.
  const connecting = state === 'connecting';
  sourcesEl.querySelectorAll('button').forEach((b) => (b.disabled = connecting));
  $('pick').disabled = connecting;
  document.querySelectorAll('.seg button').forEach((b) => (b.disabled = connecting));
  toggleBtn.disabled = state === 'connecting';
  $('toggle-label').textContent = state === 'live' ? 'Parar transmissão' : state === 'connecting' ? 'Conectando…' : 'Transmitir';
}

/* ---------- envio ---------- */

let skipUntilKey = false;
let forceKey = false;

function canSend(kind) {
  if (ws?.readyState !== WebSocket.OPEN) return false;
  if (kind !== AUDIO) {
    // Upload engasgado: descarta vídeo (sem acumular atraso) e pede um quadro-chave para recomeçar limpo.
    // No acesso remoto o limite é bem menor: atraso no controle incomoda mais que um quadro perdido.
    if (ws.bufferedAmount > (remoteMedia ? 300_000 : 1_500_000)) {
      skipUntilKey = forceKey = true;
      return false;
    }
    if (kind === VIDEO_DELTA && skipUntilKey) return false;
    if (kind === VIDEO_KEY) skipUntilKey = false;
  }
  return true;
}

function sendChunk(kind, chunk) {
  if (!canSend(kind)) return;
  const msg = new Uint8Array(9 + chunk.byteLength);
  msg[0] = kind;
  new DataView(msg.buffer).setFloat64(1, chunk.timestamp, true);
  chunk.copyTo(msg.subarray(9));
  ws.send(msg);
}

// Primeiro codec suportado: H.264 nível 4.2 (aceleração por hardware na maioria dos PCs, até 1080p60), senão VP8.
// Se o PC não aguenta 60 fps, cai para 30.
// Alguém assistindo num Discord sem H.264 pediu (pelo relay): VP8 até o fim desta transmissão.
let avoidH264 = false;
async function pickVideoConfig(width, height, res, fps) {
  for (const framerate of fps === 60 ? [60, 30] : [30]) {
    for (const codec of avoidH264 ? ['vp8'] : ['avc1.64002A', 'avc1.4D402A', 'avc1.42E02A', 'vp8']) {
      const config = {
        codec,
        width,
        height,
        bitrate: bitrateFor(res, framerate),
        framerate,
        latencyMode: 'realtime',
        ...(codec.startsWith('avc1') && { avc: { format: 'annexb' } }),
      };
      if ((await VideoEncoder.isConfigSupported(config)).supported) return config;
    }
  }
  throw new Error('este PC não consegue codificar vídeo (H.264/VP8)');
}

// Cabe na resolução escolhida mantendo a proporção da tela; nunca aumenta. Codificadores pedem dimensões pares.
function fitSize(w, h, res) {
  const scale = Math.min(1, MAX_WIDTH[res] / w, Number(res) / h);
  return [Math.round((w * scale) / 2) * 2, Math.round((h * scale) / 2) * 2];
}

// path: /ws/publish (transmitir) ou /ws/remote/host (acesso remoto, que devolve o código de 9 números).
async function connect(name, path = '/ws/publish', extra = {}) {
  const { server, password, session } = settings();
  return new Promise((resolve, reject) => {
    let sock;
    try {
      sock = new WebSocket(server.replace(/^http/, 'ws') + path);
    } catch {
      return reject(new Error('servidor')); // endereço inválido
    }
    sock.binaryType = 'arraybuffer';
    const timer = setTimeout(() => (sock.close(), reject(new Error('servidor'))), 8000);
    // Com a conta vinculada o relay tira o nome e a call da sessão (e o bot sempre avisa na call).
    sock.onopen = () => sock.send(JSON.stringify({ ...(session ? { session, password } : { name, password }), ...extra }));
    sock.onerror = () => (clearTimeout(timer), reject(new Error('servidor')));
    sock.onmessage = (e) => {
      clearTimeout(timer);
      const msg = JSON.parse(e.data);
      if (msg.type === 'ok') resolve(Object.assign(sock, { room: msg.room, code: msg.code }));
      else reject(new Error(msg.code));
    };
  });
}

/* ---------- áudio ---------- */

// PCM16 estéreo 48 kHz vindo do processo principal (áudio do PC menos o Discord).
window.capture.onAudio((chunk) => {
  if (!audioEncoder) return;
  audioQueue.push(new Int16Array(chunk.slice().buffer));
  // Guarda no máximo 200 ms: se acumular mais, descarta o mais antigo para não criar atraso.
  while (audioQueue.reduce((n, c) => n + c.length, 0) > 2 * 9600) audioQueue.shift();
});

// Codifica exatamente o tempo decorrido desde o início: som real da fila e silêncio onde faltar.
// O loopback não entrega trechos silenciosos e chega em rajadas; contar só as amostras faria o áudio adiantar ou ter buracos.
function pumpAudio(audioStart) {
  const due = Math.round(((performance.now() - audioStart) / 1000) * 48000) - audioTime;
  if (due <= 0) return;
  const out = new Int16Array(due * 2);
  let filled = 0;
  while (filled < out.length && audioQueue.length) {
    const head = audioQueue[0];
    const n = Math.min(head.length, out.length - filled);
    out.set(head.subarray(0, n), filled);
    filled += n;
    if (n === head.length) audioQueue.shift();
    else audioQueue[0] = head.subarray(n);
  }
  const data = new AudioData({
    format: 's16',
    sampleRate: 48000,
    numberOfChannels: 2,
    numberOfFrames: due,
    timestamp: (audioTime / 48000) * 1e6,
    data: out,
  });
  audioEncoder.encode(data);
  data.close();
  audioTime += due;
}

/* ---------- transmissão ---------- */

toggleBtn.onclick = () => (ws ? stop() : start());

// A própria captura já reduz para a qualidade escolhida (mantém a proporção, nunca aumenta): o quadro sai pronto
// para o codificador, sem passar por um canvas.
// Windows: o Chromium busca o quadro da captura num relógio próprio e entrega com ~2 batidas de atraso; pedir 120
// (o envio continua em 30/60 pelo pump) derrubou o atraso de ~105 para ~40 ms (medir/).
// shortcut: Mac e Linux seguem pedindo a taxa do envio até alguém medir lá (npx electron medir).
const CAPTURE_FPS = navigator.userAgentData?.platform === 'Windows' ? 120 : 0;
const captureConstraints = () => {
  const { res, fps } = quality();
  return { frameRate: Math.max(fps, CAPTURE_FPS), width: { max: MAX_WIDTH[res] }, height: { max: Number(res) }, ...(remoteMedia && { cursor: remoteMedia.cursor ? 'always' : 'never' }) };
};

// Captura a tela/janela escolhida; numa troca ao vivo substitui a anterior.
async function openSource() {
  await window.capture.selectSource(selectedId);
  const track = (await navigator.mediaDevices.getDisplayMedia({ video: captureConstraints(), audio: false })).getVideoTracks()[0];
  if (!ws) return track.stop(); // parou enquanto abria
  const old = captured;
  captured = track;
  if (old) {
    old.onended = null;
    old.stop();
  }
  // Se a janela capturada fechar, encerra a transmissão.
  track.onended = () => (remoteMedia ? remoteMedia.onFail('a captura da tela parou') : stop());

  // Cada quadro novo vai direto para o codificador; com a tela parada o Chrome quase não manda quadros, então o último
  // fica guardado e o relógio de goLive repete.
  const reader = new MediaStreamTrackProcessor({ track }).readable.getReader();
  (async () => {
    for (;;) {
      const { value, done } = await reader.read().catch(() => ({ done: true }));
      if (done) return;
      if (track !== captured) return value.close(); // captura trocada
      lastFrame?.close();
      lastFrame = value;
      encodeFresh?.();
    }
  })();
}

// (Re)cria o codificador de vídeo para a captura e a qualidade atuais. Numa troca, a config nova faz quem assiste
// recriar o decodificador e esperar o próximo quadro-chave; a conexão e o áudio seguem.
async function goLive() {
  const { res, fps: wantedFps } = quality();
  await captured.applyConstraints(captureConstraints()).catch(() => {});
  const { width: cw = 1920, height: ch = 1080 } = captured.getSettings();
  const [width, height] = fitSize(cw, ch, res);
  const videoConfig = await pickVideoConfig(width, height, res, wantedFps);
  if (!ws) return;
  const fps = videoConfig.framerate;
  log('info', `vídeo pelo WebCodecs: tela ${cw}x${ch} -> ${width}x${height} ${fps} fps, ${videoConfig.codec}, ${videoConfig.bitrate / 1e6} Mbps`);

  clearInterval(pump);
  // close() descarta o que o codificador antigo ainda tinha na fila (quadros do tamanho velho).
  if (videoEncoder?.state === 'configured') videoEncoder.close();
  videoEncoder = new VideoEncoder({
    output: (chunk) => sendChunk(chunk.type === 'key' ? VIDEO_KEY : VIDEO_DELTA, chunk),
    error: (e) => fail(`erro no vídeo: ${e.message}`),
  });
  videoEncoder.configure(videoConfig);
  ws.send(JSON.stringify({ type: 'config', video: { codec: videoConfig.codec }, audio: audioConfig }));

  let canvas = null;
  let ctx = null;
  const interval = 1000 / fps;
  let due = 0; // quando o próximo quadro deve sair
  let lastKey = -Infinity;
  const encodeLast = () => {
    // Codificador atrasado: pula este quadro em vez de acumular fila.
    if (videoEncoder.encodeQueueSize > 2) return;
    const now = performance.now();
    due = Math.max(due, now) + interval;
    const timestamp = (now - startedAt) * 1000;
    let frame;
    if (lastFrame.displayWidth === width && lastFrame.displayHeight === height) {
      frame = new VideoFrame(lastFrame, { timestamp }); // mesma imagem, sem cópia
    } else {
      // Tamanho diferente (janela redimensionada, dimensão ímpar): redimensiona no canvas.
      if (!canvas) ctx = (canvas = new OffscreenCanvas(width, height)).getContext('2d');
      ctx.drawImage(lastFrame, 0, 0, width, height);
      frame = new VideoFrame(canvas, { timestamp });
    }
    const keyFrame = forceKey || now - lastKey >= 2000; // quem entra no meio espera no máximo 2 s
    if (keyFrame) lastKey = now;
    forceKey = false;
    videoEncoder.encode(frame, { keyFrame });
    frame.close();
  };
  // Quadro novo: codifica na hora em vez de esperar o relógio. Aceita até meio quadro adiantado (a captura chega com
  // folga irregular) e na média sai `fps` por segundo.
  encodeFresh = () => performance.now() >= due - interval / 2 && encodeLast();
  // Tela parada (sem quadros novos): repete o último.
  pump = setInterval(() => {
    if (audioEncoder) pumpAudio(startedAt);
    if (lastFrame && performance.now() >= due + interval / 2) encodeLast();
  }, interval);

  showLive(height, fps, wantedFps);
}

function showLive(height, fps, wantedFps) {
  if (remoteMedia) return remoteMedia.onLive(height, fps);
  const parts = [`Ao vivo em ${height}p ${fps} fps.`];
  if (fps < wantedFps) parts.push('Este PC não aguenta 60 fps, então ficou em 30.');
  if (!audioInfo.hasAudio) parts.push('Sem som: no Mac vai só o vídeo.');
  if (avoidH264) parts.push('Em VP8: alguém não consegue ver o formato normal.');
  setState('live', parts.join(' '));
}

/* ---------- vídeo pelo ajudante nativo (laele-captura; contrato: docs/modulo-nativo.md) ---------- */

// Captura e H.264 fora do Chromium (bem menos CPU). Qualquer falha volta ao WebCodecs (openSource + goLive) sem
// derrubar quem assiste: config nova e quadro-chave. A volta vale até o fim desta transmissão.
let native = null; // { port, started, offset, timer, pending }

// Abre o ajudante; null quando não há (sem binário, LAELE_SEM_NATIVO=1).
function openNative() {
  return new Promise((resolve) => {
    const onPort = (e) => {
      if (e.source !== window || e.data !== 'laele-nativo') return;
      removeEventListener('message', onPort);
      const port = e.ports[0];
      const n = { port, started: false, offset: 0, timer: null, pending: null };
      port.onmessage = ({ data }) => native === n && onNative(data);
      resolve(n);
    };
    addEventListener('message', onPort);
    window.capture.nativeOpen().catch((e) => ipcError(e)).then((reason) => {
      if (!reason) return; // a porta chega pela mensagem
      removeEventListener('message', onPort);
      log('info', `ajudante nativo indisponível: ${reason}`);
      resolve(null);
    });
  });
}

function onNative(data) {
  if (data instanceof Uint8Array) {
    // Pacote no formato do relay; o timestamp (µs desde o iniciar) vai para a base de tempo do som.
    const view = new DataView(data.buffer, data.byteOffset);
    view.setFloat64(1, view.getFloat64(1, true) + native.offset, true);
    if (canSend(data[0])) ws.send(data);
    if (forceKey) {
      forceKey = false;
      native.port.postMessage({ cmd: 'chave' });
    }
    return;
  }
  const { evento } = data;
  if (evento === 'config') {
    clearTimeout(native.timer);
    ws?.send(JSON.stringify({ type: 'config', video: { codec: data.codec }, audio: audioConfig }));
    log('info', `vídeo pelo ajudante nativo: ${data.largura}x${data.altura} ${data.fps} fps, ${data.codec}`);
    showLive(data.altura, data.fps, quality().fps);
    native.pending?.(true);
    native.pending = null;
  }
  if (evento === 'indisponivel') dropNativeLive(`ajudante indisponível (${data.motivo})`);
  if (evento === 'saiu') dropNativeLive(`o ajudante ${data.motivo}`);
  if (evento === 'erro' && data.fatal) dropNativeLive(`erro no ajudante (${data.mensagem})`);
}

// Fecha o ajudante. Quem esperava a config dele (applyVideo) segue no WebCodecs; devolve true se ninguém esperava.
function dropNative(reason) {
  const n = native;
  if (!n) return false;
  native = null;
  clearTimeout(n.timer);
  n.port.postMessage({ cmd: 'parar' });
  n.port.close();
  log('info', `ajudante nativo fechado: ${reason}`);
  if (n.pending) return n.pending(false), false;
  return true;
}

// Falha no meio da transmissão: troca para o WebCodecs ao vivo.
const dropNativeLive = (reason) => dropNative(reason) && ws && (remoteMedia ? remoteMedia.onNativeLost() : liveChange(() => applyVideo(true)));

// iniciar/trocar com a fonte e a qualidade atuais; true quando chegou a config.
async function nativeApply() {
  await window.capture.selectSource(selectedId); // restaura janela minimizada
  const n = native;
  if (!n) return false;
  const { res, fps } = quality();
  const cmd = n.started ? 'trocar' : 'iniciar';
  if (!n.started) n.offset = (performance.now() - startedAt) * 1000;
  n.started = true;
  // Acesso remoto: a tela virtual pelo nome do monitor e, no modo normal, sem desenhar o cursor (quem controla vê o dele).
  const fonte = { id: selectedId, ...(remoteMedia?.monitor && { monitor: remoteMedia.monitor }) };
  n.port.postMessage({ cmd, fonte, res: Number(res), fps, bitrate: bitrateFor(res, fps), cursor: remoteMedia?.cursor ?? true });
  // O som segue no relógio de goLive enquanto ele não roda.
  clearInterval(pump);
  pump = setInterval(() => audioEncoder && pumpAudio(startedAt), 1000 / 30);
  return new Promise((resolve) => {
    n.pending = resolve;
    n.timer = setTimeout(() => dropNative(`sem config do ajudante em 3 s depois de "${cmd}"`), 3000);
  });
}

// Vídeo com a fonte e a qualidade atuais: pelo ajudante quando dá, senão pelo WebCodecs.
async function applyVideo(sourceChanged) {
  if (native && avoidH264) dropNative('pediram VP8 (evitar-h264)');
  if (native && (await nativeApply())) return;
  if (!ws) return;
  if (sourceChanged || !captured) await openSource();
  await goLive();
}

// Trocas ao vivo (tela, qualidade) uma de cada vez; se falhar, encerra com a mensagem de erro.
let changing = Promise.resolve();
function liveChange(fn) {
  changing = changing.then(async () => {
    if (app.dataset.state !== 'live' && !remoteMedia) return;
    try {
      await fn();
    } catch (err) {
      log('erro', 'falha ao trocar durante a transmissão:', err.stack ?? err.message);
      if (ws) fail(err.message);
    }
  });
}

async function start() {
  const { name } = settings();
  if (!selectedId) return setState('error', 'Escolha uma tela ou janela para mostrar.');

  setState('connecting', 'Conectando ao servidor…');
  try {
    ws = await connect(name);
    showViewers(0);
    // Fora de call num servidor com o bot: quem assiste digita este código na atividade.
    $('room').hidden = !ws.room;
    $('room-code').textContent = ws.room ?? '';
    ws.onmessage = (e) => {
      const msg = JSON.parse(e.data);
      if (msg.type === 'viewers') showViewers(msg.count);
      if (msg.type === 'evitar-h264' && !avoidH264) {
        log('info', 'alguém não consegue ver H.264: trocando para VP8');
        avoidH264 = true;
        liveChange(() => applyVideo(false));
      }
    };
    ws.onclose = (e) => {
      if (ws) log('erro', `conexão com o servidor caiu (código ${e.code}${e.reason ? `, ${e.reason}` : ''})`);
      if (!ws) return;
      stop();
      setState('error', 'A conexão com o servidor caiu. Tente de novo em instantes.');
    };

    await startMedia(true);
  } catch (err) {
    const msg = err.message;
    log('erro', 'falha ao iniciar a transmissão:', err.stack ?? msg);
    stop();
    startError(msg, name);
  }
}

// Captura, codificação e som indo para `ws` (a transmissão ou, no acesso remoto, quem controla).
async function startMedia(withBeep) {
  native = await openNative();
  if (!native) await openSource();
  if (!ws) return;
  if (withBeep) {
    beep(true);
    await new Promise((r) => setTimeout(r, 300)); // o bipe termina antes de a captura de som começar
  }
  // No Mac não há captura de som: a transmissão vai só com vídeo (a config sai sem "audio").
  const { audio: hasAudio } = await window.capture.startAudio();
  audioInfo = { hasAudio };
  audioConfig = undefined;
  if (hasAudio) {
    audioEncoder = new AudioEncoder({
      output: (chunk) => sendChunk(AUDIO, chunk),
      error: (e) => fail(`erro no áudio: ${e.message}`),
    });
    audioConfig = { codec: 'opus', sampleRate: 48000, numberOfChannels: 2, bitrate: 128_000 };
    audioEncoder.configure(audioConfig);
  }

  audioQueue = [];
  audioTime = 0;
  startedAt = performance.now();
  await applyVideo(false);
}

// Mensagem para os erros ao conectar no relay (transmitir ou acesso remoto).
function startError(msg, name) {
  if (msg === 'senha') return showSetup('Senha errada. Confira com quem cuida do servidor.');
  if (msg === 'bloqueado') return showSetup('Muitas senhas erradas seguidas. Espere 10 minutos e tente de novo.');
  if (msg === 'limite') return setState('error', 'Muitas tentativas de transmitir seguidas. Espere alguns minutos e tente de novo.');
  if (msg === 'conta') return setState('error', 'Sua conta já está transmitindo em outro lugar. Pare aquela transmissão e tente de novo.');
  if (msg === 'nome') {
    const who = settings().session ? me?.name ?? 'você' : name;
    return setState('error', `Já tem alguém transmitindo como ${who}.${settings().session ? '' : ' Troque seu nome em "Alterar servidor ou senha".'}`);
  }
  if (msg === 'sessao') {
    localStorage.removeItem('session');
    return showSetup('Este servidor pede a conta do Discord vinculada.');
  }
  if (msg === 'discord') return setState('error', 'Sua conta do Discord não está em nenhum servidor do bot (ou o bot está fora do ar).');
  if (msg === 'servidor') return setState('error', SERVER_DOWN);
  setState('error', `Não deu para transmitir: ${msg}`);
}

$('room-code').onclick = async () => {
  const code = $('room-code').textContent;
  try {
    await navigator.clipboard.writeText(code);
    $('room-code').textContent = 'Copiado!';
    setTimeout(() => $('room-code').textContent === 'Copiado!' && ($('room-code').textContent = code), 1200);
  } catch (e) {
    log('erro', `não copiou o código da sala: ${e.message}`);
  }
};

function showViewers(n) {
  $('viewers-text').textContent = n === 0 ? 'Ninguém assistindo ainda' : n === 1 ? '1 pessoa assistindo' : `${n} pessoas assistindo`;
}

function fail(text) {
  if (remoteMedia) return remoteMedia.onFail(text);
  stop();
  setState('error', `Não deu para transmitir: ${text}`);
}

function stop() {
  const sock = ws;
  ws = null;
  sock?.close();
  stopMedia();
  setState('idle', 'Transmissão encerrada');
}

// Para captura, codificadores e som (a conexão fica com quem chamou).
function stopMedia() {
  dropNative('transmissão parou');
  window.capture.stopAudio();
  clearInterval(pump);
  encodeFresh = null;
  for (const enc of [videoEncoder, audioEncoder]) if (enc?.state === 'configured') enc.close();
  videoEncoder = audioEncoder = null;
  audioQueue = [];
  lastFrame?.close();
  lastFrame = null;
  captured?.stop();
  captured = null;
  skipUntilKey = forceKey = false;
  avoidH264 = false;
}

/* ---------- barra da janela, versão e atualização ---------- */

$('minimize').onclick = () => window.capture.windowAction('minimize');
$('close').onclick = () => window.capture.windowAction('close');

const aboutBtn = $('about');
const aboutPanel = $('about-panel');
const updateBtn = $('update');
const updateStatus = $('update-status');
window.capture.version().then((v) => ($('version').textContent = v));

async function checkUpdate() {
  updateStatus.textContent = 'Procurando atualização…';
  updateBtn.hidden = true;
  try {
    const { latest, newer } = await window.capture.checkUpdate();
    updateStatus.textContent = newer ? `Versão ${latest} disponível.` : 'Você está na versão mais recente.';
    updateBtn.hidden = !newer;
    $('update-dot').hidden = !newer;
  } catch (e) {
    log('aviso', 'não consegui procurar atualização:', e.message);
    updateStatus.textContent = 'Não consegui procurar atualização. Confira a internet.';
  }
}
checkUpdate(); // ao abrir o app: acende o ponto no botão se houver versão nova

function toggleAbout(open) {
  aboutPanel.hidden = !open;
  aboutBtn.setAttribute('aria-expanded', open);
  if (open) checkUpdate();
}
aboutBtn.onclick = () => toggleAbout(aboutPanel.hidden);
document.addEventListener('pointerdown', (e) => !aboutPanel.hidden && !e.target.closest('.about') && toggleAbout(false));
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && !aboutPanel.hidden) {
    toggleAbout(false);
    aboutBtn.focus();
  }
});

updateBtn.onclick = async () => {
  // O app fecha para o instalador rodar: a transmissão (ou o acesso remoto) cairia.
  if (ws || remoteOn()) return (updateStatus.textContent = 'Pare a transmissão e o acesso remoto antes de atualizar.');
  updateBtn.disabled = true;
  updateStatus.textContent = 'Baixando…';
  try {
    if ((await window.capture.installUpdate()) === 'browser') {
      updateStatus.textContent = 'O download abriu no navegador. Instale por cima da versão atual.';
      updateBtn.disabled = false;
    }
  } catch (e) {
    log('erro', 'falha ao atualizar:', e.message);
    updateStatus.textContent = `Não deu para atualizar: ${e.message}`;
    updateBtn.disabled = false;
  }
};
window.capture.onUpdateProgress((pct) => {
  updateStatus.textContent = pct < 100 ? `Baixando… ${pct}%` : 'Instalando… o laele viewer fecha e abre de novo sozinho.';
});

// Já configurado: abre direto, sem pedir nada.
if (settings().server && (settings().session || settings().name)) showApp();
else showSetup();
