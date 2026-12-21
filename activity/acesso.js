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
//   { t: 'solta' }            solta tudo (a janela perdeu o foco)
import '@fontsource-variable/unbounded';
import '@fontsource-variable/figtree';

const $ = (id) => document.getElementById(id);
const form = $('entrar');
const codeInput = $('code');
const sessionEl = $('sessao');
const canvas = $('screen');
const ctx = canvas.getContext('2d');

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
function wantedSize(modo) {
  const dpr = devicePixelRatio || 1;
  const [w, h] = modo === 'jogo' ? [screen.width, screen.height] : [innerWidth, innerHeight];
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
        if (msg.audio) {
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
  releaseAll(s);
  s.ws.close();
  for (const d of [s.video, s.audio]) if (d && d.state !== 'closed') d.close();
}

function showForm(error = '') {
  if (document.fullscreenElement) document.exitFullscreen();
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
$('full').onclick = async () => {
  if (document.fullscreenElement) return document.exitFullscreen();
  try {
    await sessionEl.requestFullscreen({ navigationUI: 'hide' });
    await navigator.keyboard?.lock?.().catch(() => {});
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
  idleTimer = setTimeout(() => sessionEl.classList.add('idle'), 2500);
}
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
function toVideo(e) {
  const r = canvas.getBoundingClientRect();
  if (!canvas.width) return null;
  const scale = Math.min(r.width / canvas.width, r.height / canvas.height);
  const w = canvas.width * scale;
  const h = canvas.height * scale;
  const x = (e.clientX - r.left - (r.width - w) / 2) / w;
  const y = (e.clientY - r.top - (r.height - h) / 2) / h;
  return { x: Math.min(1, Math.max(0, x)), y: Math.min(1, Math.max(0, y)), inside: x >= 0 && x <= 1 && y >= 0 && y <= 1 };
}

const gameMode = () => session?.modo === 'jogo';
const locked = () => document.pointerLockElement === canvas;
const controlling = () => (gameMode() ? locked() : !!session?.ok);

function showLockHint() {
  $('lock-hint').hidden = !gameMode() || locked();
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
  if (!gameMode() || !locked()) return;
  if (e.movementX || e.movementY) emit({ t: 'r', x: Math.round(e.movementX), y: Math.round(e.movementY) });
});
canvas.addEventListener('pointermove', (e) => {
  if (gameMode() || !session?.ok) return;
  const p = toVideo(e);
  if (p?.inside) emit({ t: 'm', x: p.x, y: p.y });
});

const BUTTON = { 0: 0, 1: 1, 2: 2, 3: 3, 4: 4 };
canvas.addEventListener('pointerdown', (e) => {
  if (!session?.ok) return;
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
  if (!session?.ok || gameMode()) return;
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

codeInput.focus();
