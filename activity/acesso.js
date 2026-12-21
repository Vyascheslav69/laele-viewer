// Acesso remoto: digita o código que o laele viewer mostra no PC, vê a tela dele e controla mouse, teclado e controle.
// Vídeo e som chegam pelo relay no mesmo formato das transmissões (server/relay.js, "acesso remoto"); a entrada vai
// de volta como texto: { type: 'in', e: [eventos] }. Eventos (o laele viewer confere cada um):
//   { t: 'm', x, y }          mouse na posição x, y (0 a 1 sobre a imagem)          modo normal
//   { t: 'r', x, y }          mouse andou x, y pixels (mouse preso)                  modo jogo
//   { t: 'b', b, d }          botão b (0 esquerdo, 1 meio, 2 direito, 3 voltar, 4 avançar) apertado (d 1) ou solto (d 0)
//   { t: 'w', x, y }          rodinha em 1/120 de "clique" (y > 0 rola para cima, x > 0 para a direita)
//   { t: 'k', c, d }          tecla física c (KeyboardEvent.code) apertada ou solta
//   { t: 'g', i, b, lx, ly, rx, ry, lt, rt }  controle i: botões no formato do XInput, eixos -32768..32767, gatilhos 0..255
//   { t: 'g-', i }            controle i desligou
//   { t: 'txt', s }           texto do teclado do celular (até 64 caracteres, sem quebras de linha)
//   { t: 'solta' }            solta tudo (a janela perdeu o foco)
import '@fontsource-variable/unbounded';
import '@fontsource-variable/figtree';

const $ = (id) => document.getElementById(id);
const form = $('entrar');
const codeInput = $('code');
const sessionEl = $('sessao');
const canvas = $('screen');
const ctx = canvas.getContext('2d');

// Celular ou tablet (tela de toque, sem mouse): touchpad, teclado do aparelho e controle na tela.
const touch = matchMedia('(hover: none) and (pointer: coarse)').matches;
document.documentElement.classList.toggle('touch', touch);
if (touch) for (const el of document.querySelectorAll('[data-touch]')) el.textContent = el.dataset.touch;

const VIDEO_KEY = 0;
const AUDIO = 2;
const VIDEO_OPTIONS = [{ optimizeForLatency: true }, {}, { hardwareAcceleration: 'prefer-software' }];

/* ---------- entrar ---------- */

const formatCode = (s) => s.replace(/\D/g, '').slice(0, 9).replace(/(\d{3})(?=\d)/g, '$1 ');
codeInput.addEventListener('input', () => {
  const at = codeInput.selectionStart === codeInput.value.length;
  codeInput.value = formatCode(codeInput.value);
  if (at) codeInput.selectionStart = codeInput.selectionEnd = codeInput.value.length;
  $('error').textContent = '';
});
// ?codigo=123456789 no endereço já preenche (o laele viewer mostra esse link).
const fromUrl = new URLSearchParams(location.search).get('codigo');
if (fromUrl) codeInput.value = formatCode(fromUrl);

const savedMode = (() => {
  try {
    return localStorage.getItem('modo-remoto');
  } catch {
    return null;
  }
})();
form.querySelector(`input[value="${savedMode === 'normal' ? 'normal' : 'jogo'}"]`).checked = true;
const mode = () => form.querySelector('input[name="modo"]:checked').value;

const ERRORS = {
  codigo: 'Código não encontrado. Confira no laele viewer do PC (ele muda toda vez que o acesso remoto liga).',
  bloqueado: 'Muitos códigos errados seguidos. Espere 10 minutos e tente de novo.',
  ocupado: 'Já tem alguém controlando este PC agora.',
};

form.onsubmit = (e) => {
  e.preventDefault();
  const code = codeInput.value.replace(/\D/g, '');
  if (code.length !== 9) return ($('error').textContent = 'O código tem 9 números.');
  if (!('VideoDecoder' in window)) return ($('error').textContent = 'Este navegador não mostra o vídeo. Use o Chrome, o Edge ou o Firefox atualizados.');
  try {
    localStorage.setItem('modo-remoto', mode());
  } catch {}
  open(code, mode());
};

/* ---------- sessão ---------- */

let session = null; // { ws, code, modo, ... }
const audioCtx = new AudioContext({ latencyHint: 'interactive', sampleRate: 48000 });
const gain = audioCtx.createGain();
gain.connect(audioCtx.destination);
let soundOn = true;
let nextAudio = 0;

// Tamanho pedido ao PC: no modo jogo a tela inteira deste aparelho; no normal, a janela (texto nítido, pixel a pixel).
// O PC cria uma tela virtual desse tamanho (até 1080p).
// No celular, sempre deitada: a tela do aparelho na horizontal (o PC fica com um formato normal de monitor).
function wantedSize(modo) {
  const dpr = devicePixelRatio || 1;
  const [w, h] = touch
    ? [Math.max(screen.width, screen.height), Math.min(screen.width, screen.height)]
    : modo === 'jogo' ? [screen.width, screen.height] : [innerWidth, innerHeight];
  const even = (v) => Math.max(2, Math.round((v * dpr) / 2) * 2);
  return { largura: Math.min(7680, Math.max(320, even(w))), altura: Math.min(4320, Math.max(240, even(h))) };
}

function setNotice(kind, title = '', sub = '') {
  const n = $('notice');
  n.hidden = !kind;
  if (!kind) return;
  n.dataset.kind = kind;
  $('notice-title').textContent = title;
  $('notice-sub').textContent = sub;
  $('again').hidden = kind !== 'ended';
}

function open(code, modo) {
  close();
  form.hidden = true;
  sessionEl.hidden = false;
  sessionEl.dataset.modo = modo;
  document.title = 'Conectando… · Acesso remoto';
  setNotice('loading', 'Conectando ao PC…', modo === 'jogo' ? 'Modo jogos' : 'Modo uso normal');
  audioCtx.resume();

  const proto = location.protocol === 'https:' ? 'wss' : 'ws';
  const ws = new WebSocket(`${proto}://${location.host}/ws/remote/join`);
  ws.binaryType = 'arraybuffer';
  const s = { ws, code, modo, video: null, audio: null, config: null, needKey: true, option: 0, frames: 0, ok: false, bytes: 0, shown: 0, lastKeyAsk: 0 };
  session = s;
  touchStart(modo);
  const sendJson = (msg) => ws.readyState === WebSocket.OPEN && ws.send(JSON.stringify(msg));
  s.send = sendJson;

  ws.onopen = () => sendJson({ type: 'hello', code, modo, fps: modo === 'jogo' ? 60 : 30, ...wantedSize(modo) });

  const askKey = () => {
    if (performance.now() - s.lastKeyAsk < 500) return;
    s.lastKeyAsk = performance.now();
    sendJson({ type: 'chave' });
  };

  const setupVideo = () => {
    s.video = new VideoDecoder({
      output: (frame) => {
        if (canvas.width !== frame.displayWidth || canvas.height !== frame.displayHeight) {
          canvas.width = frame.displayWidth;
          canvas.height = frame.displayHeight;
        }
        ctx.drawImage(frame, 0, 0);
        frame.close();
        s.shown++;
        if (!s.frames++) {
          setNotice(null);
          showLockHint();
          if (touch) drawCursor();
        }
      },
      // Antes da primeira imagem, erro = o aparelho recusou esta configuração: tenta a próxima.
      error: (e) => {
        if (session !== s) return;
        if (!s.frames && ++s.option >= VIDEO_OPTIONS.length) {
          return setNotice('ended', 'Não dá para mostrar a tela aqui', `Este aparelho não decodifica ${s.config.video.codec} (${e.message}).`);
        }
        s.needKey = true;
        setupVideo();
        askKey();
      },
    });
    s.video.configure({ codec: s.config.video.codec, ...VIDEO_OPTIONS[s.option] });
  };

  ws.onmessage = async (e) => {
    if (session !== s) return;
    if (typeof e.data === 'string') {
      const msg = JSON.parse(e.data);
      if (msg.type === 'error') {
        s.error = msg.code;
        return;
      }
      if (msg.type === 'ok') {
        s.ok = true;
        $('who').textContent = msg.name;
        document.title = `${msg.name} · Acesso remoto`;
        setNotice('loading', `Conectado ao PC de ${msg.name}`, 'Preparando a tela…');
        return;
      }
      if (msg.type === 'aviso') return onHostNotice(msg);
      if (msg.video) {
        s.config = msg;
        for (const d of [s.video, s.audio]) if (d && d.state !== 'closed') d.close();
        s.needKey = true;
        s.option = 0;
        s.frames = 0;
        setupVideo();
        s.audio = null;
        if (msg.audio && 'AudioDecoder' in window) {
          s.audio = new AudioDecoder({ output: playAudio, error: () => {} });
          s.audio.configure(msg.audio);
        }
      }
      return;
    }
    s.bytes += e.data.byteLength;
    const kind = new Uint8Array(e.data, 0, 1)[0];
    const timestamp = new DataView(e.data).getFloat64(1, true);
    const data = new Uint8Array(e.data, 9);
    if (kind === AUDIO) {
      if (s.audio?.state === 'configured') s.audio.decode(new EncodedAudioChunk({ type: 'key', timestamp, data }));
      return;
    }
    if (s.video?.state !== 'configured') return;
    // Atrasado: descarta até o próximo quadro-chave e pede um (no modo jogo o atraso importa mais que a imagem).
    const limit = s.modo === 'jogo' ? 1 : 3;
    if (kind !== VIDEO_KEY && (s.needKey || s.video.decodeQueueSize > limit)) {
      s.needKey = true;
      return askKey();
    }
    s.needKey = false;
    s.video.decode(new EncodedVideoChunk({ type: kind === VIDEO_KEY ? 'key' : 'delta', timestamp, data }));
  };

  ws.onclose = (e) => {
    if (session !== s) return;
    releaseAll();
    for (const d of [s.video, s.audio]) if (d && d.state !== 'closed') d.close();
    if (!s.ok) {
      session = null;
      showForm(ERRORS[s.error] ?? 'Não consegui falar com o servidor. Tente de novo em instantes.');
      return;
    }
    if (document.pointerLockElement) document.exitPointerLock();
    const texts = {
      4000: ['O PC desligou o acesso remoto', 'Ligue de novo no laele viewer para conectar.'],
      4001: ['O código foi trocado no PC', 'Volte e digite o código novo.'],
    };
    const [title, sub] = texts[e.code] ?? ['A conexão caiu', 'Confira a internet e conecte de novo.'];
    setNotice('ended', title, sub);
    $('again').dataset.back = e.code === 4000 || e.code === 4001 ? 'form' : 'again';
  };
}

// Avisos do laele viewer (sem tela virtual, sem driver de controle).
function onHostNotice(msg) {
  if (msg.texto) {
    const t = $('toast') ?? Object.assign(document.createElement('p'), { id: 'toast', className: 'toast' });
    t.textContent = msg.texto;
    sessionEl.append(t);
    clearTimeout(t.timer);
    t.hidden = false;
    t.timer = setTimeout(() => (t.hidden = true), 8000);
  }
}

function playAudio(data) {
  if (!soundOn || audioCtx.state !== 'running') return data.close();
  const buffer = audioCtx.createBuffer(data.numberOfChannels, data.numberOfFrames, data.sampleRate);
  for (let c = 0; c < data.numberOfChannels; c++) data.copyTo(buffer.getChannelData(c), { planeIndex: c, format: 'f32-planar' });
  data.close();
  const src = audioCtx.createBufferSource();
  src.buffer = buffer;
  src.connect(gain);
  const now = audioCtx.currentTime;
  // ~40 ms à frente; se escorregar, realinha (o atraso não acumula).
  if (nextAudio < now + 0.015 || nextAudio > now + 0.2) nextAudio = now + 0.04;
  src.start(nextAudio);
  nextAudio += buffer.duration;
}

function close() {
  const s = session;
  session = null;
  if (!s) return;
  touchStop(s);
  releaseAll(s);
  s.ws.close();
  for (const d of [s.video, s.audio]) if (d && d.state !== 'closed') d.close();
}

function showForm(error = '') {
  if (document.fullscreenElement) document.exitFullscreen();
  touchStop();
  sessionEl.hidden = true;
  form.hidden = false;
  $('error').textContent = error;
  document.title = 'Acesso remoto · laele viewer';
  codeInput.focus();
}

$('leave').onclick = () => {
  close();
  showForm();
};
$('again').onclick = () => {
  const s = { code: codeInput.value.replace(/\D/g, ''), modo: sessionEl.dataset.modo };
  if ($('again').dataset.back === 'form') return showForm();
  open(s.code, s.modo);
};

/* ---------- barra, som, tela cheia ---------- */

$('sound').onclick = () => {
  soundOn = !soundOn;
  gain.gain.value = soundOn ? 1 : 0;
  audioCtx.resume();
  syncSound();
};
const syncSound = () => {
  sessionEl.classList.toggle('muted', !soundOn);
  $('sound').setAttribute('aria-label', soundOn ? 'Silenciar' : 'Ativar som');
};
syncSound();

// Tela cheia trava o teclado inteiro (Esc, Alt+Tab, tecla Windows vão para o PC; segure Esc para sair) onde o navegador deixa.
// iPhone não deixa a página ficar em tela cheia: o botão some (lá, "Adicionar à Tela de Início" faz quase o mesmo).
$('full').hidden = !document.fullscreenEnabled;
$('full').onclick = async () => {
  if (document.fullscreenElement) return document.exitFullscreen();
  try {
    await sessionEl.requestFullscreen({ navigationUI: 'hide' });
    await navigator.keyboard?.lock?.().catch(() => {});
    if (touch) await screen.orientation?.lock?.('landscape').catch(() => {}); // celular: deita a tela
  } catch {}
};
document.addEventListener('fullscreenchange', () => {
  sessionEl.classList.toggle('is-full', !!document.fullscreenElement);
  if (!document.fullscreenElement) navigator.keyboard?.unlock?.();
});

// Barra some depois de 2,5 s sem mexer o mouse perto dela (no modo jogo com o mouse preso, fica escondida).
let idleTimer = null;
function wake() {
  sessionEl.classList.remove('idle');
  clearTimeout(idleTimer);
  idleTimer = setTimeout(() => sessionEl.classList.add('idle'), touch ? 4000 : 2500);
}
$('handle').onclick = wake;
sessionEl.addEventListener('pointermove', (e) => !document.pointerLockElement && e.clientY < 90 && wake());
wake();

// fps e taxa de dados a cada segundo, no canto da barra.
setInterval(() => {
  const s = session;
  if (!s) return;
  $('stats').textContent = s.frames ? `${canvas.width}×${canvas.height} · ${s.shown} fps · ${((s.bytes * 8) / 1e6).toFixed(1)} Mbps` : '';
  s.shown = 0;
  s.bytes = 0;
}, 1000);

/* ---------- entrada ---------- */

let queue = [];
let flushQueued = false;
// Eventos do mesmo instante vão juntos numa mensagem só, logo em seguida (sem esperar o próximo quadro).
function emit(ev) {
  if (!session?.ok || session.ws.readyState !== WebSocket.OPEN) return;
  queue.push(ev);
  if (flushQueued) return;
  flushQueued = true;
  queueMicrotask(() => {
    flushQueued = false;
    const e = queue;
    queue = [];
    // Movimentos seguidos do mesmo tipo viram um só (absoluto: o último; relativo: a soma).
    const out = [];
    for (const ev of e) {
      const prev = out.at(-1);
      if (prev?.t === 'm' && ev.t === 'm') out[out.length - 1] = ev;
      else if (prev?.t === 'r' && ev.t === 'r') out[out.length - 1] = { t: 'r', x: prev.x + ev.x, y: prev.y + ev.y };
      else out.push(ev);
    }
    session?.send({ type: 'in', e: out });
  });
}

const pressedKeys = new Set();
const pressedButtons = new Set();
function releaseAll(s = session) {
  pressedKeys.clear();
  pressedButtons.clear();
  if (s?.ok && s.ws.readyState === WebSocket.OPEN) s.ws.send(JSON.stringify({ type: 'in', e: [{ t: 'solta' }] }));
}

// Parte do canvas onde a imagem aparece de fato (object-fit: contain deixa faixas pretas).
function videoRect() {
  const r = canvas.getBoundingClientRect();
  if (!canvas.width) return null;
  const scale = Math.min(r.width / canvas.width, r.height / canvas.height);
  const w = canvas.width * scale;
  const h = canvas.height * scale;
  return { left: r.left + (r.width - w) / 2, top: r.top + (r.height - h) / 2, w, h };
}
function toVideo(e) {
  const v = videoRect();
  if (!v) return null;
  const x = (e.clientX - v.left) / v.w;
  const y = (e.clientY - v.top) / v.h;
  return { x: Math.min(1, Math.max(0, x)), y: Math.min(1, Math.max(0, y)), inside: x >= 0 && x <= 1 && y >= 0 && y <= 1 };
}

const gameMode = () => session?.modo === 'jogo';
const locked = () => document.pointerLockElement === canvas;
const controlling = () => (gameMode() && !touch ? locked() : !!session?.ok);

function showLockHint() {
  $('lock-hint').hidden = touch || !gameMode() || locked();
}
document.addEventListener('pointerlockchange', () => {
  showLockHint();
  if (!locked() && gameMode()) releaseAll();
  sessionEl.classList.toggle('locked', locked());
});

async function lockPointer() {
  try {
    // Sem a aceleração do sistema deste aparelho: o jogo no PC recebe o movimento como veio do mouse.
    await canvas.requestPointerLock({ unadjustedMovement: true });
  } catch {
    try {
      await canvas.requestPointerLock();
    } catch {}
  }
}

// Mouse preso: pointerrawupdate chega antes do próximo quadro (menos atraso) onde existe.
const moveEvent = 'onpointerrawupdate' in window ? 'pointerrawupdate' : 'pointermove';
canvas.addEventListener(moveEvent, (e) => {
  if (e.pointerType === 'touch' || !gameMode() || !locked()) return;
  if (e.movementX || e.movementY) emit({ t: 'r', x: Math.round(e.movementX), y: Math.round(e.movementY) });
});
canvas.addEventListener('pointermove', (e) => {
  if (e.pointerType === 'touch' || gameMode() || !session?.ok) return;
  const p = toVideo(e);
  if (p?.inside) emit({ t: 'm', x: p.x, y: p.y });
});

const BUTTON = { 0: 0, 1: 1, 2: 2, 3: 3, 4: 4 };
canvas.addEventListener('pointerdown', (e) => {
  if (e.pointerType === 'touch' || !session?.ok) return;
  canvas.focus();
  audioCtx.resume();
  if (gameMode() && !locked()) {
    e.preventDefault();
    return lockPointer(); // o primeiro clique só prende o mouse
  }
  const b = BUTTON[e.button];
  if (b === undefined) return;
  e.preventDefault();
  if (!gameMode()) {
    const p = toVideo(e);
    if (!p?.inside) return;
    canvas.setPointerCapture(e.pointerId);
    emit({ t: 'm', x: p.x, y: p.y });
  }
  pressedButtons.add(b);
  emit({ t: 'b', b, d: 1 });
});
canvas.addEventListener('pointerup', (e) => {
  if (e.pointerType === 'touch') return;
  const b = BUTTON[e.button];
  if (b === undefined || !pressedButtons.delete(b)) return;
  e.preventDefault();
  emit({ t: 'b', b, d: 0 });
});
canvas.addEventListener('contextmenu', (e) => e.preventDefault());
// Botões voltar/avançar do mouse não podem sair desta página.
addEventListener('mouseup', (e) => (e.button === 3 || e.button === 4) && session && e.preventDefault());

// Rodinha: em pixels (~100 por clique), linhas (3 por clique) ou páginas; o resto fracionado fica para a próxima.
let wheelRest = { x: 0, y: 0 };
canvas.addEventListener(
  'wheel',
  (e) => {
    if (!controlling()) return;
    e.preventDefault();
    const per = e.deltaMode === 1 ? 40 : e.deltaMode === 2 ? 800 : 1;
    wheelRest.x += (e.deltaX * per * 120) / 100;
    wheelRest.y -= (e.deltaY * per * 120) / 100;
    const x = Math.trunc(wheelRest.x);
    const y = Math.trunc(wheelRest.y);
    if (!x && !y) return;
    wheelRest = { x: wheelRest.x - x, y: wheelRest.y - y };
    emit({ t: 'w', x, y });
  },
  { passive: false }
);

// Teclado: a tecla física (code), não a letra: o layout do teclado do PC decide o que sai.
const sessionKeys = (e) => session?.ok && !sessionEl.hidden && controlling() && e.code && e.code !== 'Unidentified';
addEventListener('keydown', (e) => {
  if (!sessionKeys(e)) return;
  if (e.target === kbdInput && !hardwareCombo(e)) return; // texto do teclado do celular: vai pelo campo (kbdInput)
  // Sem tela cheia o navegador fica com o Esc (soltar o mouse) e o F11 (tela cheia).
  if (!document.fullscreenElement && (e.code === 'F11' || (e.code === 'Escape' && locked()))) return;
  e.preventDefault();
  if (e.repeat && pressedKeys.has(e.code)) return emit({ t: 'k', c: e.code, d: 1 }); // repetição de quem segura
  pressedKeys.add(e.code);
  emit({ t: 'k', c: e.code, d: 1 });
});
addEventListener('keyup', (e) => {
  if (!pressedKeys.delete(e.code)) return;
  e.preventDefault();
  emit({ t: 'k', c: e.code, d: 0 });
});
// Trocou de janela/aba com algo apertado: solta tudo no PC (senão a tecla fica "presa" lá).
addEventListener('blur', () => releaseAll());
document.addEventListener('visibilitychange', () => document.hidden && releaseAll());

// Modo normal: a janela mudou de tamanho, a tela do PC acompanha (espera parar de redimensionar).
let resizeTimer = null;
addEventListener('resize', () => {
  if (!session?.ok || gameMode() || touch) return; // celular: o tamanho é o da tela, não o da janela (teclado aberto)
  clearTimeout(resizeTimer);
  resizeTimer = setTimeout(() => session?.send({ type: 'tela', ...wantedSize('normal') }), 700);
});

/* ---------- controle (gamepad) ---------- */

// Botões do mapeamento padrão do navegador -> bits do XInput (controle do Xbox).
const XINPUT = [0x1000, 0x2000, 0x4000, 0x8000, 0x0100, 0x0200, 0, 0, 0x0020, 0x0010, 0x0040, 0x0080, 0x0001, 0x0002, 0x0004, 0x0008, 0x0400];
const pads = new Map(); // índice -> último estado mandado (texto)
const axis = (v) => Math.max(-32768, Math.min(32767, Math.round((Math.abs(v) < 0.04 ? 0 : v) * 32767)));
const trigger = (b) => Math.round((b?.value ?? 0) * 255);

export function padState(p) {
  let b = 0;
  p.buttons.forEach((btn, i) => btn.pressed && XINPUT[i] && (b |= XINPUT[i]));
  const a = p.axes;
  return { t: 'g', i: p.index, b, lx: axis(a[0] ?? 0), ly: -axis(a[1] ?? 0), rx: axis(a[2] ?? 0), ry: -axis(a[3] ?? 0), lt: trigger(p.buttons[6]), rt: trigger(p.buttons[7]) };
}

function pollPads() {
  requestAnimationFrame(pollPads);
  if (!session?.ok) return;
  const seen = new Set();
  for (const p of navigator.getGamepads?.() ?? []) {
    if (!p?.connected || p.index > 3) continue;
    seen.add(p.index);
    const st = padState(p);
    const key = JSON.stringify(st);
    if (pads.get(p.index) === key) continue;
    pads.set(p.index, key);
    emit(st);
  }
  for (const i of pads.keys()) if (!seen.has(i)) pads.delete(i), emit({ t: 'g-', i });
}
requestAnimationFrame(pollPads);

/* ---------- celular e tablet ---------- */

// Toque vira touchpad: o dedo arrasta um ponteiro (desenhado aqui no modo normal; no modo jogo o PC desenha o dele).
//   1 dedo: arrasta = move · toque = clique · toque, toque e arrasta = arrastar com o botão apertado
//   2 dedos: arrasta = rola · toque = botão direito
const kbdInput = $('kbd-input');
const cursorEl = $('cursor');
const cursor = { x: 0.5, y: 0.5 };
const fingers = new Map(); // pointerId -> { x, y }
let gesture = null; // { n, t0, moved, sx, sy }
let lastTap = 0;
let dragging = false;
let padOn = true;

function touchStart(modo) {
  if (!touch) return;
  cursor.x = cursor.y = 0.5;
  padOn = modo === 'jogo';
  syncPad();
  const help = $('touch-help');
  help.hidden = modo === 'jogo';
  clearTimeout(help.timer);
  help.timer = setTimeout(() => (help.hidden = true), 7000);
}

function touchStop(s = session) {
  if (!touch) return;
  fingers.clear();
  gesture = null;
  dragging = false;
  $('pad').hidden = true;
  cursorEl.hidden = true;
  $('keys').hidden = true;
  kbdInput.blur();
  if (vpadSent && s?.ok && s.ws.readyState === WebSocket.OPEN) s.ws.send(JSON.stringify({ type: 'in', e: [{ t: 'g-', i: VPAD }] }));
  vpadSent = null;
  Object.assign(vpad, { b: 0, lx: 0, ly: 0, rx: 0, ry: 0, lt: 0, rt: 0 });
}

function drawCursor() {
  const v = videoRect();
  cursorEl.hidden = !v || gameMode() || !session?.frames;
  if (cursorEl.hidden) return;
  cursorEl.style.transform = `translate(${v.left + cursor.x * v.w}px, ${v.top + cursor.y * v.h}px)`;
}
addEventListener('resize', () => touch && drawCursor());

// Mais rápido = vai mais longe (como num touchpad de notebook).
const accel = (d) => 1 + Math.min(1, Math.abs(d) / 20);

function moveBy(dx, dy) {
  const v = videoRect();
  if (!v) return;
  if (gameMode()) {
    // modo jogo: movimento relativo em pixels da tela do PC
    const k = canvas.width / v.w;
    return emit({ t: 'r', x: Math.round(dx * accel(dx) * k), y: Math.round(dy * accel(dy) * k) });
  }
  cursor.x = Math.min(1, Math.max(0, cursor.x + (dx * accel(dx)) / v.w));
  cursor.y = Math.min(1, Math.max(0, cursor.y + (dy * accel(dy)) / v.h));
  emit({ t: 'm', x: cursor.x, y: cursor.y });
  drawCursor();
}

const click = (b) => {
  emit({ t: 'b', b, d: 1 });
  emit({ t: 'b', b, d: 0 });
};

canvas.addEventListener('pointerdown', (e) => {
  if (e.pointerType !== 'touch' || !session?.ok) return;
  e.preventDefault();
  audioCtx.resume();
  canvas.setPointerCapture(e.pointerId);
  fingers.set(e.pointerId, { x: e.clientX, y: e.clientY });
  const now = performance.now();
  if (fingers.size === 1) {
    gesture = { n: 1, t0: now, moved: 0 };
    // segundo toque logo depois de um toque: segura o botão esquerdo e arrasta
    if (now - lastTap < 300) {
      dragging = true;
      emit({ t: 'b', b: 0, d: 1 });
    }
  } else if (gesture) gesture.n = Math.max(gesture.n, fingers.size);
});

canvas.addEventListener('pointermove', (e) => {
  const f = fingers.get(e.pointerId);
  if (!f || !gesture) return;
  const dx = e.clientX - f.x;
  const dy = e.clientY - f.y;
  f.x = e.clientX;
  f.y = e.clientY;
  gesture.moved += Math.abs(dx) + Math.abs(dy);
  if (fingers.size === 1 && gesture.n === 1) return moveBy(dx, dy);
  if (fingers.size === 2) {
    // dois dedos: o conteúdo acompanha o dedo (dedo descendo = rola para cima); só o dedo mais recente conta
    const y = Math.round(dy * 2.5);
    const x = Math.round(-dx * 2.5);
    if (y || x) emit({ t: 'w', x: 0, y }), x && emit({ t: 'w', x, y: 0 });
  }
});

function fingerUp(e) {
  if (!fingers.delete(e.pointerId) || !gesture) return;
  if (fingers.size) return;
  const g = gesture;
  gesture = null;
  const quick = performance.now() - g.t0 < 260 && g.moved < 14;
  if (dragging) {
    dragging = false;
    emit({ t: 'b', b: 0, d: 0 });
    lastTap = 0;
    return;
  }
  if (!quick) return;
  if (g.n === 1) {
    click(0);
    lastTap = performance.now();
  } else if (g.n === 2) click(2);
}
canvas.addEventListener('pointerup', fingerUp);
canvas.addEventListener('pointercancel', fingerUp);

/* teclado do celular: o texto digitado no campo escondido vai como texto; Enter e apagar viram teclas */

const SENTINEL = '\u200b\u200b\u200b\u200b'; // o "apagar" do Android só funciona com algo no campo
let composing = false;
let typed = SENTINEL;
const mods = new Set(); // Ctrl, Alt, Shift travados pela fileira de teclas

const tap = (code) => {
  for (const m of mods) emit({ t: 'k', c: m, d: 1 });
  emit({ t: 'k', c: code, d: 1 });
  emit({ t: 'k', c: code, d: 0 });
  for (const m of mods) emit({ t: 'k', c: m, d: 0 });
  clearMods();
};
const clearMods = () => {
  mods.clear();
  for (const b of document.querySelectorAll('#keys [data-mod]')) b.setAttribute('aria-pressed', 'false');
};
// Letra ou número com Ctrl/Alt travado: vai como tecla (Ctrl+C, Alt+F4…); o resto vai como texto.
const keyFor = (ch) => (/^[a-z]$/i.test(ch) ? `Key${ch.toUpperCase()}` : /^[0-9]$/.test(ch) ? `Digit${ch}` : ch === ' ' ? 'Space' : null);

function resetField() {
  typed = SENTINEL;
  kbdInput.value = SENTINEL;
  kbdInput.setSelectionRange(SENTINEL.length, SENTINEL.length);
}

function sendTyped(text) {
  let buf = '';
  const flush = () => {
    for (let i = 0; i < buf.length; i += 64) emit({ t: 'txt', s: [...buf].slice(i, i + 64).join('') });
    buf = '';
  };
  for (const ch of text) {
    if (ch === '\n') {
      flush();
      tap('Enter');
    } else if (mods.size && keyFor(ch)) {
      flush();
      tap(keyFor(ch));
    } else if (ch >= ' ') buf += ch;
  }
  flush();
}

kbdInput.addEventListener('compositionstart', () => (composing = true));
kbdInput.addEventListener('compositionend', () => {
  composing = false;
  queueMicrotask(() => !composing && kbdInput.value.length > 40 && resetField());
});
// Compara o campo com o que já foi mandado: o que sumiu vira Backspace, o que entrou vira texto. Assim a correção
// automática do teclado ("teh" -> "the") e as sugestões também chegam certas ao PC.
kbdInput.addEventListener('input', () => {
  const now = kbdInput.value;
  let i = 0;
  while (i < typed.length && i < now.length && typed[i] === now[i]) i++;
  const removed = [...typed.slice(i)].length;
  const added = now.slice(i);
  typed = now;
  for (let k = 0; k < removed; k++) tap('Backspace');
  if (added) sendTyped(added);
  if (!composing && (now.length < SENTINEL.length || now.length > 40 || !now.startsWith(SENTINEL))) resetField();
});
// Teclado físico ligado no tablet com o campo em foco: atalhos e teclas sem texto vão como teclas.
const hardwareCombo = (e) => e.ctrlKey || e.altKey || e.metaKey || (e.key.length > 1 && !['Backspace', 'Enter', 'Unidentified', 'Process', 'Dead'].includes(e.key));

$('kbd').onclick = () => {
  if (document.activeElement === kbdInput) return kbdInput.blur();
  resetField();
  kbdInput.focus();
};
kbdInput.addEventListener('focus', () => {
  $('keys').hidden = false;
  $('touch-help').hidden = true;
  $('kbd').setAttribute('aria-pressed', 'true');
  placeKeys();
});
kbdInput.addEventListener('blur', () => {
  $('keys').hidden = true;
  $('kbd').setAttribute('aria-pressed', 'false');
  clearMods();
});
// A fileira de teclas fica logo acima do teclado do aparelho (que no iPhone cobre a página sem redimensionar).
function placeKeys() {
  const vv = visualViewport;
  const keys = $('keys');
  if (!vv || keys.hidden) return;
  keys.style.top = `${vv.offsetTop + vv.height - keys.offsetHeight - 8}px`;
}
visualViewport?.addEventListener('resize', placeKeys);
visualViewport?.addEventListener('scroll', placeKeys);

for (const b of document.querySelectorAll('#keys button')) {
  b.addEventListener('pointerdown', (e) => e.preventDefault()); // o teclado do aparelho continua aberto
  b.addEventListener('click', () => {
    if (b.dataset.mod) {
      const on = !mods.has(b.dataset.mod);
      on ? mods.add(b.dataset.mod) : mods.delete(b.dataset.mod);
      return b.setAttribute('aria-pressed', String(on));
    }
    tap(b.dataset.code);
  });
}

/* controle na tela (modo jogo): vira um controle de Xbox no PC, como os de verdade (índice 3, depois dos físicos) */

const VPAD = 3;
const vpad = { b: 0, lx: 0, ly: 0, rx: 0, ry: 0, lt: 0, rt: 0 };
let vpadSent = null;
function sendPad() {
  const st = { t: 'g', i: VPAD, ...vpad };
  const key = JSON.stringify(st);
  if (key === vpadSent) return;
  vpadSent = key;
  emit(st);
}
const buzz = () => navigator.vibrate?.(8);

function syncPad() {
  const show = touch && padOn && gameMode();
  $('pad').hidden = !show;
  $('pad-btn').hidden = !touch || !gameMode();
  $('pad-btn').setAttribute('aria-pressed', String(show));
  if (!show && vpadSent) {
    Object.assign(vpad, { b: 0, lx: 0, ly: 0, rx: 0, ry: 0, lt: 0, rt: 0 });
    emit({ t: 'g-', i: VPAD });
    vpadSent = null;
  }
}
$('pad-btn').onclick = () => {
  padOn = !padOn;
  syncPad();
};

for (const btn of document.querySelectorAll('#pad .pb')) {
  const press = (on) => {
    if (btn.dataset.t) vpad[btn.dataset.t] = on ? 255 : 0;
    else vpad.b = on ? vpad.b | Number(btn.dataset.b) : vpad.b & ~Number(btn.dataset.b);
    btn.classList.toggle('on', on);
    sendPad();
  };
  btn.addEventListener('pointerdown', (e) => {
    e.preventDefault();
    btn.setPointerCapture(e.pointerId);
    press(true);
    buzz();
  });
  for (const ev of ['pointerup', 'pointercancel']) btn.addEventListener(ev, () => press(false));
  btn.addEventListener('contextmenu', (e) => e.preventDefault());
}

// Analógicos: o dedo arrasta a bolinha (raio = metade da base). Toque rápido sem arrastar = apertar o analógico (L3/R3).
for (const stick of document.querySelectorAll('#pad .stick')) {
  const knob = stick.querySelector('.knob');
  const [ax, ay] = stick.dataset.s === 'l' ? ['lx', 'ly'] : ['rx', 'ry'];
  let id = null;
  let t0 = 0;
  let far = 0;
  const set = (e) => {
    const r = stick.getBoundingClientRect();
    const rad = r.width / 2;
    let dx = e.clientX - (r.left + rad);
    let dy = e.clientY - (r.top + rad);
    const len = Math.hypot(dx, dy);
    if (len > rad) (dx *= rad / len), (dy *= rad / len);
    far = Math.max(far, len);
    knob.style.transform = `translate(${dx}px, ${dy}px)`;
    vpad[ax] = Math.round((dx / rad) * 32767);
    vpad[ay] = Math.round((-dy / rad) * 32767);
    sendPad();
  };
  stick.addEventListener('pointerdown', (e) => {
    e.preventDefault();
    if (id !== null) return;
    id = e.pointerId;
    t0 = performance.now();
    far = 0;
    stick.setPointerCapture(id);
    stick.classList.add('on');
    set(e);
  });
  stick.addEventListener('pointermove', (e) => e.pointerId === id && set(e));
  const up = (e) => {
    if (e.pointerId !== id) return;
    id = null;
    stick.classList.remove('on');
    knob.style.transform = '';
    vpad[ax] = vpad[ay] = 0;
    const bit = Number(stick.dataset.b3);
    if (performance.now() - t0 < 200 && far < stick.offsetWidth * 0.2) {
      vpad.b |= bit;
      sendPad();
      buzz();
      setTimeout(() => {
        vpad.b &= ~bit;
        sendPad();
      }, 90);
    } else sendPad();
  };
  stick.addEventListener('pointerup', up);
  stick.addEventListener('pointercancel', up);
}

codeInput.focus();
