// Relay das transmissões: recebe vídeo/áudio já codificados do laele viewer e repassa para quem assiste.
// Protocolo binário (cada mensagem): [tipo u8][timestamp float64 LE, µs][dados]
//   tipo 0 = vídeo quadro-chave, 1 = vídeo delta, 2 = áudio (Opus)
// Texto (JSON): hello/ok/error na entrada do laele viewer, "config" (codecs) repassado aos espectadores,
// "viewers" (quantos assistem) para o laele viewer e "ping" (apontar na tela) entre espectadores.
// Quem pode assistir: ver "quem pode assistir" abaixo. Acesso remoto (controlar o PC pelo site): ver "acesso remoto".
import { createServer as createHttp } from 'node:http';
import { createServer as createHttps } from 'node:https';
import { createHash, createHmac, randomBytes, randomInt, timingSafeEqual } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { extname, join } from 'node:path';
import { WebSocketServer } from 'ws';
import * as bot from './bot.js';

const PORT = Number(process.env.PORT ?? 8787);
// Modo normal: só localhost (o acesso de fora passa pelo Vite e pelo túnel). Modo Pterodactyl: HOST=0.0.0.0 e STATIC_DIR.
const HOST = process.env.HOST ?? '127.0.0.1';
// Pasta com a atividade já compilada (activity/dist). Sem ela, quem serve a página é o Vite.
const STATIC_DIR = process.env.STATIC_DIR;
// HTTPS direto, sem ninguém na frente (hospedagem só com painel): caminhos do certificado e da chave (ex.: do acme.sh).
// shortcut: lidos uma vez ao iniciar; reinicie o relay depois de renovar o certificado.
const TLS = process.env.TLS_CERT && process.env.TLS_KEY
  ? { cert: readFileSync(process.env.TLS_CERT), key: readFileSync(process.env.TLS_KEY) }
  : null;
const PASSWORD_FILE = process.env.PASSWORD_FILE ?? new URL('../SENHA-TRANSMISSOR.txt', import.meta.url);
const VIDEO_KEY = 0;
const VIDEO_DELTA = 1;
const AUDIO = 2;
// Acima disso o espectador está atrasado: descarta vídeo até o próximo quadro-chave em vez de acumular atraso.
const MAX_BUFFERED = 1_000_000;

const sha = (s) => createHash('sha256').update(s).digest();
// shortcut: a senha é lida uma vez ao iniciar; reinicie o relay depois de trocá-la.
// Variável SENHA_TRANSMISSOR (painel do Pterodactyl) ou linha 2 do arquivo.
let passwordLine = process.env.SENHA_TRANSMISSOR?.trim();
if (!passwordLine) try {
  passwordLine = readFileSync(PASSWORD_FILE, 'utf8').split(/\r?\n/)[1]?.trim();
} catch {
  // arquivo ausente: cai na mensagem abaixo
}
// Com login do Discord (DISCORD_CLIENT_SECRET e bot) a senha é opcional: sem ela, a conta do Discord basta para transmitir.
if (!passwordLine && !(process.env.DISCORD_CLIENT_SECRET && bot.enabled)) {
  console.error('Falta a senha (relay sem bot do Discord): defina SENHA_TRANSMISSOR ou crie SENHA-TRANSMISSOR.txt com a senha na linha 2.');
  process.exit(1);
}
const passwordHash = passwordLine ? sha(passwordLine) : null;
export const checkPassword = (p) => !!passwordHash && typeof p === 'string' && timingSafeEqual(sha(p), passwordHash);

// O endereço do túnel é público: depois de 5 senhas erradas o IP fica 10 minutos sem poder tentar (nem com a certa).
const MAX_FAILS = 5;
const LOCK_MS = 10 * 60_000;
const fails = new Map(); // ip -> { count, last }
// Túnel, Vite, Caddy ou nginx na frente: o IP vem do cabeçalho da Cloudflare ou do último X-Forwarded-For (o que o
// proxy acrescentou). Só vale para conexões desta máquina ou de PROXY_CONFIAVEL (IPs separados por vírgula; terminado em
// "." vale a faixa, ex.: "172.18." para o nginx do host chegando pela rede do Docker). De outro lugar seria forjável.
const TRUSTED = String(process.env.PROXY_CONFIAVEL ?? '').split(',').map((s) => s.trim()).filter(Boolean);
const trustedProxy = (remote) => {
  const ip = remote.replace(/^::ffff:/, '');
  return /^127\.|^::1$/.test(ip) || TRUSTED.some((t) => (t.endsWith('.') ? ip.startsWith(t) : ip === t));
};
// Com HTTPS direto (TLS) não há proxy: qualquer cabeçalho de IP seria de quem acessa, então vale só a conexão.
const clientIp = (req) => {
  const remote = req.socket.remoteAddress ?? '';
  if (TLS) return ipKey(remote);
  // Com nginx (TUNEL=nao) não há Cloudflare: um CF-Connecting-IP só pode ter vindo de quem acessa, forjado.
  const cf = process.env.TUNEL !== 'nao' && req.headers['cf-connecting-ip'];
  const fwd = trustedProxy(remote) && (cf || String(req.headers['x-forwarded-for'] ?? '').split(',').pop().trim());
  return ipKey(String(fwd || remote));
};
// 'ok', 'senha' (errada) ou 'bloqueado' (errou demais).
export function tryPassword(ip, password) {
  const now = Date.now();
  const f = fails.get(ip);
  if (f && now - f.last > LOCK_MS) fails.delete(ip);
  else if (f?.count >= MAX_FAILS) return 'bloqueado';
  if (checkPassword(password)) return fails.delete(ip), 'ok';
  if (fails.size > 10_000) for (const [k, v] of fails) if (now - v.last > LOCK_MS) fails.delete(k);
  const count = (fails.get(ip)?.count ?? 0) + 1;
  fails.set(ip, { count, last: now });
  if (count === MAX_FAILS) console.log(`  ${ip} errou a senha ${MAX_FAILS} vezes: bloqueado por ${LOCK_MS / 60_000} min`);
  return count >= MAX_FAILS ? 'bloqueado' : 'senha';
}

/* ---------- login com o Discord (OAuth2) ---------- */

// Com DISCORD_CLIENT_SECRET (server/.env) e o bot no ar, quem transmite entra com a conta do Discord: o nome vem do
// apelido no servidor e o aviso vai para a call em que a pessoa está. Sem isso, vale o nome digitado no laele viewer.
const CLIENT_SECRET = process.env.DISCORD_CLIENT_SECRET;
// Decide pela configuração, nunca pelo bot estar conectado agora: com o bot caído o relay recusa (não aceita nome digitado).
// Objeto exportado só para o teste trocar por um Discord de mentira.
export const discord = { login: () => !!CLIENT_SECRET && bot.enabled, member: (id) => bot.member(id) };
const discordLogin = () => discord.login();

// Sessão = id do Discord assinado: nada fica guardado e ela continua valendo depois de reiniciar o relay.
const sessionKey = CLIENT_SECRET ? sha(`laele-sessao:${CLIENT_SECRET}`) : null;
const sign = (id) => createHmac('sha256', sessionKey).update(id).digest('base64url');
export const makeSession = (id) => `${id}.${sign(id)}`;
export function sessionUser(session) {
  const [id, mac] = String(session ?? '').split('.');
  if (!sessionKey || !/^\d{1,20}$/.test(id) || !mac) return null;
  const a = Buffer.from(mac);
  const b = Buffer.from(sign(id));
  return a.length === b.length && timingSafeEqual(a, b) ? id : null;
}

// Endereço público por onde o pedido chegou (túnel, Vite ou direto).
function publicOrigin(req) {
  if (TLS) return `https://${req.headers.host}`;
  const proto = String(req.headers['x-forwarded-proto'] ?? 'http').split(',')[0];
  return `${proto}://${req.headers['x-forwarded-host'] ?? req.headers.host}`;
}

// O laele viewer pede a autorização ao Discord aberto no PC (RPC local) e manda aqui o código; o relay confirma com
// o Discord quem autorizou e devolve a sessão. Só quem clicou em "Autorizar" no próprio Discord recebe a sessão.
async function onDiscordCode(req, res) {
  if (!discordLogin() || !bot.ready()) return res.writeHead(503).end();
  let body = '';
  for await (const chunk of req) if ((body += chunk).length > 4096) return res.writeHead(413).end();
  const code = (() => { try { return JSON.parse(body).code; } catch { return null; } })();
  if (typeof code !== 'string' || !code) return res.writeHead(400).end();
  try {
    let token = null;
    // Código do RPC não tem redirect_uri; se o Discord exigir um, usa o endereço de volta cadastrado no portal.
    for (const redirect of [null, `${publicOrigin(req)}/auth/callback`]) {
      const params = new URLSearchParams({ grant_type: 'authorization_code', code });
      if (redirect) params.set('redirect_uri', redirect);
      const r = await fetch('https://discord.com/api/oauth2/token', {
        method: 'POST',
        headers: { Authorization: `Basic ${Buffer.from(`${bot.applicationId()}:${CLIENT_SECRET}`).toString('base64')}` },
        body: params,
      });
      if (r.ok) {
        token = await r.json();
        break;
      }
      console.error(`Login do Discord: troca do código${redirect ? ' (com redirect)' : ''} respondeu ${r.status} ${await r.text()}`);
    }
    if (!token) return res.writeHead(401).end();
    const user = await fetch('https://discord.com/api/users/@me', { headers: { Authorization: `Bearer ${token.access_token}` } })
      .then((r) => (r.ok ? r.json() : Promise.reject(new Error(`usuário: ${r.status}`))));
    console.log(`  conta do Discord vinculada: ${user.username}`);
    res.writeHead(200, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' });
    return res.end(JSON.stringify({ session: makeSession(user.id) }));
  } catch (e) {
    console.error(`Login do Discord falhou (${e.message})`);
    return res.writeHead(502).end();
  }
}

// "Júlia", "julia" e " JULIA " são o mesmo nome.
export const sameName = (a, b) => {
  const norm = (s) => s.normalize('NFD').replace(/[̀-ͯ]/g, '').trim().toLowerCase();
  return norm(a) === norm(b);
};
const idOf = (name) => Buffer.from(name).toString('base64url');

/* ---------- quem pode assistir ---------- */

// Cada transmissão tem um escopo: 'g:<servidor>' (quem transmite está numa call de um servidor com o bot) ou
// 'r:<código>' (fora de call, em grupo/DM ou sem login do Discord: o laele viewer mostra o código da sala).
// A atividade manda o número da sessão (instance_id, que o Discord põe no endereço dela) e o relay pergunta ao Discord
// onde ela foi aberta: trocar o servidor no endereço não adianta e o endereço aberto no navegador não vê nada.
// shortcut: quem está na call pode copiar o número da sessão para alguém de fora; fechar isso exigiria login do Discord.
const ROOM_CHARS = 'ABCDEFGHJKMNPQRSTUVWXYZ23456789'; // sem 0/O, 1/I/L
export const newRoom = () => Array.from(randomBytes(6), (b) => ROOM_CHARS[b % ROOM_CHARS.length]).join('');
// "k7p-29q", "K7P 29Q" e "K7P29Q" são o mesmo código.
export const normRoom = (s) => {
  const code = String(s ?? '').toUpperCase().replace(/[^A-Z0-9]/g, '');
  return code.length === 6 ? code : null;
};
export const showRoom = (code) => `${code.slice(0, 3)}-${code.slice(3)}`;

// Sem bot configurado (relay de teste) não há como confirmar a sessão: tudo aparece para todos.
const INSTANCE_TTL = 60_000;
const instances = new Map(); // instance_id -> { at, place: Promise<{ guildId } | null> }

// Até `max` vezes por chave a cada 10 min. Usado para não deixar ninguém gastar o bot com o Discord (pedidos que dão
// 404 demais rendem bloqueio temporário do bot inteiro) nem chutar códigos de sala.
// left(chave): quantas ainda cabem; hit(chave): conta uma e diz se coube; refund(chave): devolve uma.
export function limiter(max, windowMs = 10 * 60_000) {
  const hits = new Map(); // chave -> { start, count }
  const entry = (key) => {
    const now = Date.now();
    let h = hits.get(key);
    if (!h || now - h.start > windowMs) {
      if (hits.size > 10_000) for (const [k, v] of hits) if (now - v.start > windowMs) hits.delete(k);
      h = { start: now, count: 0 };
      hits.set(key, h);
    }
    return h;
  };
  return {
    left: (key) => max - entry(key).count,
    hit: (key) => ++entry(key).count <= max,
    refund: (key) => void (entry(key).count = Math.max(0, entry(key).count - 1)),
  };
}
const lookupsPerIp = limiter(30); // sessões novas conferidas por IP (abrir a atividade algumas vezes cabe com folga)
// Sessões que não existem (ou erro), somando todos os IPs: abaixo das 10 mil respostas inválidas em 10 min que bloqueiam
// o bot. A cota é reservada antes de perguntar (pedidos ao mesmo tempo não furam o teto) e devolvida se a sessão existe.
const lookupsFailed = limiter(5000);
const wrongRooms = limiter(10); // por IP + sessão: quem chuta não trava quem divide o IP (CGNAT)
const wrongRoomsPerInstance = limiter(50); // e por sessão, contra muitos IPv6 na mesma sessão
// IPv6 conta pela faixa /64: uma conexão doméstica troca os últimos 64 bits à vontade.
export function ipKey(ip) {
  if (!ip.includes(':') || ip.startsWith('::ffff:')) return ip;
  const [head, tail = ''] = ip.split('::');
  const h = head ? head.split(':') : [];
  const t = tail ? tail.split(':') : [];
  return [...h, ...Array(Math.max(0, 8 - h.length - t.length)).fill('0'), ...t].slice(0, 4).join(':') + '::/64';
}

function instanceOf(instanceId, ip, lookup) {
  if (!/^i-[\w-]{1,120}$/.test(instanceId ?? '')) return null; // formato do Discord: i-<números>-gc-…
  const now = Date.now();
  let c = instances.get(instanceId);
  if (c && now - c.at < INSTANCE_TTL) return c;
  if (lookupsFailed.left('') <= 0 || !lookupsPerIp.hit(ipKey(ip))) return null;
  lookupsFailed.hit('');
  for (const [k, v] of instances) if (instances.size > 2000 || now - v.at > INSTANCE_TTL) instances.delete(k); else break; // os mais antigos primeiro
  c = { at: now, place: null };
  c.place = lookup(instanceId).then((place) => (place && lookupsFailed.refund(''), place), (e) => {
    console.error(`Bot: não consegui conferir a sessão da atividade (${e.message})`);
    instances.delete(instanceId); // erro do Discord não fica guardado: tenta de novo no próximo pedido
    return null;
  });
  instances.set(instanceId, c);
  return c;
}

// O que esta atividade pode ver: null (nada), 'tudo' (relay de teste) ou um Set de escopos.
// room: código digitado; depois de 10 códigos errados em 10 min (do mesmo IP na mesma sessão) para de testar códigos.
// lookup: quem pergunta ao Discord (troca só no teste).
export async function viewerScopes(instanceId, room, ip, lookup = bot.enabled && bot.activityInstance) {
  if (!lookup) return 'tudo';
  const c = instanceOf(instanceId, ip, lookup);
  const place = c && (await c.place);
  if (!place) return null;
  const scopes = new Set();
  if (place.guildId) scopes.add(`g:${place.guildId}`);
  const code = normRoom(room);
  // Os contadores só andam com código errado; com a cota gasta nem o certo é testado.
  const guesser = `${ipKey(ip)} ${instanceId}`;
  if (code && wrongRooms.left(guesser) > 0 && wrongRoomsPerInstance.left(instanceId) > 0) {
    if ([...streams.values()].some((s) => s.scope === `r:${code}`)) scopes.add(`r:${code}`);
    else wrongRooms.hit(guesser), wrongRoomsPerInstance.hit(instanceId);
  }
  return scopes;
}
export const canSee = (stream, scopes) => scopes === 'tudo' || !!scopes?.has(stream.scope);

const streams = new Map(); // id -> { name, scope, config, viewers: Set<WebSocket>, publisher, avatar }

const send = (ws, msg) => ws.readyState === ws.OPEN && ws.send(JSON.stringify(msg));
// Quem transmite vê no laele viewer quantas pessoas estão assistindo.
const sendViewers = (stream) => send(stream.publisher, { type: 'viewers', count: stream.viewers.size });

// Foto do Discord de quem transmite, baixada uma vez e servida pelo relay (a atividade só acessa o próprio endereço).
async function loadAvatar(stream, url) {
  const r = await fetch(url, { signal: AbortSignal.timeout(5000) });
  if (!r.ok) throw new Error(`foto: ${r.status}`);
  const body = Buffer.from(await r.arrayBuffer());
  if (body.length < 256 * 1024) stream.avatar = { type: r.headers.get('content-type') ?? 'image/png', body };
}

// Codificadores H.264 por hardware às vezes só mandam SPS/PPS (a configuração do vídeo) no primeiro quadro-chave:
// quem entra depois nunca consegue decodificar. O relay guarda os últimos e completa os quadros-chave que vierem sem.
const START_CODE = Buffer.from([0, 0, 0, 1]);
// Unidades NAL do começo do quadro (Annex B) até o primeiro pedaço de imagem: { type, at (código de início), start, end }.
function leadingNals(data) {
  const nals = [];
  for (let i = 0; i + 3 < data.length; i++) {
    if (data[i] || data[i + 1] || data[i + 2] !== 1) continue;
    const at = i > 0 && data[i - 1] === 0 ? i - 1 : i;
    if (nals.length) nals.at(-1).end = at;
    const type = data[i + 3] & 0x1f;
    nals.push({ type, at, start: i + 3, end: data.length });
    if (type >= 1 && type <= 5) break;
    i += 3;
  }
  return nals;
}
// Recebe a mensagem inteira ([tipo][timestamp][dados]) de um quadro-chave H.264 e devolve a mesma ou uma completada.
export function completeKeyframe(stream, msg) {
  const data = msg.subarray(9);
  const nals = leadingNals(data);
  const params = nals.filter((n) => n.type === 7 || n.type === 8);
  if (params.some((n) => n.type === 7) && params.some((n) => n.type === 8)) {
    stream.paramSets = Buffer.concat(params.flatMap((n) => [START_CODE, data.subarray(n.start, n.end)]));
    return msg;
  }
  if (!stream.paramSets) return msg;
  if (!stream.completing) console.log(`  ${stream.name}: quadros-chave sem SPS/PPS, o relay completa para quem entra depois`);
  stream.completing = true;
  const at = nals.find((n) => n.type !== 9)?.at ?? 0; // depois do delimitador de quadro (AUD), se houver
  return Buffer.concat([msg.subarray(0, 9), data.subarray(0, at), stream.paramSets, data.subarray(at)]);
}

// Tentativas de transmitir por IP (com ou sem sucesso): sem senha, qualquer conta dos servidores do bot pode tentar.
const publishesPerIp = limiter(30);

// Confere quem quer transmitir ou abrir o acesso remoto: limite por IP, senha e conta do Discord.
// Devolve { name, owner, call, avatarUrl } ou null (já mandou o erro e fechou a conexão).
async function checkPublisher(ws, ip, hello) {
  if (!publishesPerIp.hit(ip)) return send(ws, { type: 'error', code: 'limite' }), ws.close(4029, 'limite'), null;
  // A senha, se configurada, vale sempre (também com login do Discord); sem senha basta a conta do Discord.
  if (passwordHash || !discordLogin()) {
    const pass = tryPassword(ip, hello.password);
    if (pass !== 'ok') return send(ws, { type: 'error', code: pass }), ws.close(4003, pass), null;
  }
  let name = String(hello.name ?? '').trim().slice(0, 32);
  let call = null;
  let avatarUrl = null;
  if (discordLogin()) {
    // Com login do Discord o nome digitado não vale: ninguém transmite com o nome de outra pessoa.
    const userId = sessionUser(hello.session);
    if (!userId) return send(ws, { type: 'error', code: 'sessao' }), ws.close(4003, 'sessão'), null;
    const who = await discord.member(userId).catch(() => null);
    if (!who) return send(ws, { type: 'error', code: 'discord' }), ws.close(4003, 'fora dos servidores'), null;
    name = who.name.trim().slice(0, 32);
    call = who.channel; // o bot sempre avisa na call em que a pessoa está (só vê calls de servidores)
    avatarUrl = who.avatar;
    if (ws.readyState !== ws.OPEN) return null; // desistiu enquanto conferia
  }
  if (!name) return send(ws, { type: 'error', code: 'nome-vazio' }), ws.close(4002, 'nome'), null;
  // owner: conta do Discord vinculada no laele viewer.
  return { name, owner: sessionUser(hello.session), call, avatarUrl };
}

// Repassa um pacote de mídia a quem assiste. Atrasado: descarta vídeo até o próximo quadro-chave em vez de acumular.
function sendMedia(v, kind, data) {
  if (!v || v.readyState !== v.OPEN) return; // acesso remoto: o PC pode mandar vídeo antes de alguém conectar
  if (kind !== AUDIO) {
    if (kind === VIDEO_DELTA && v.needKey) return;
    if (v.bufferedAmount > MAX_BUFFERED) return void (v.needKey = true);
    if (kind === VIDEO_KEY) v.needKey = false;
  } else if (v.bufferedAmount > 2 * MAX_BUFFERED) return;
  v.send(data, { binary: true });
}

function onPublish(ws, ip) {
  let id = null;
  let stream = null;
  const helloTimer = setTimeout(() => ws.close(4001, 'sem hello'), 5000);

  let helloSeen = false;
  ws.on('message', async (data, isBinary) => {
    if (!stream) {
      if (helloSeen) return; // nada chega antes do "ok"; ignora enquanto confere o hello
      helloSeen = true;
      clearTimeout(helloTimer);
      let hello;
      try {
        hello = JSON.parse(data);
      } catch {
        return ws.close(4002, 'hello inválido');
      }
      const who = await checkPublisher(ws, ip, hello);
      if (!who) return;
      const { name, owner, call, avatarUrl } = who;
      // A atividade de quem transmite não abre a própria live sozinha (owner).
      // Uma transmissão por conta (o apelido muda de servidor para servidor, então o nome sozinho não garante).
      if (owner && [...streams.values()].some((s) => s.owner === owner)) {
        return send(ws, { type: 'error', code: 'conta' }), ws.close(4009, 'conta já transmitindo');
      }
      if ([...streams.values()].some((s) => sameName(s.name, name))) {
        return send(ws, { type: 'error', code: 'nome' }), ws.close(4009, 'nome em uso');
      }
      id = idOf(name);
      let room = null;
      if (!call) do room = newRoom(); while ([...streams.values()].some((s) => s.scope === `r:${room}`));
      const scope = call ? `g:${call.guildId}` : `r:${room}`;
      stream = { name, scope, config: null, viewers: new Set(), publisher: ws, avatar: null, owner };
      streams.set(id, stream);
      console.log(`+ ${name} começou a transmitir${room ? ' numa sala com código' : ''}`);
      if (avatarUrl) loadAvatar(stream, avatarUrl).catch((e) => console.error(`  sem foto de ${name} (${e.message})`));
      // Aviso no Discord com o link da atividade, na call em que a pessoa está (login do Discord).
      stream.announcement = bot
        .announce(name, call?.guildId, call?.id)
        .then((msg) => {
          if (msg) console.log(`  aviso enviado em #${msg.channel.name} (${msg.url})`);
          return msg;
        })
        .catch((e) => {
          console.error(`Bot: não consegui avisar no Discord (${e.message})`);
          return null;
        });
      return send(ws, room ? { type: 'ok', room: showRoom(room) } : { type: 'ok' });
    }

    if (!isBinary) {
      const msg = JSON.parse(data);
      if (msg.type === 'config') {
        stream.config = JSON.stringify(msg);
        stream.avc = String(msg.video?.codec).startsWith('avc1');
        stream.paramSets = null; // codificador novo: configuração nova
        for (const v of stream.viewers) {
          v.needKey = true;
          v.send(stream.config);
        }
      }
      return;
    }

    const kind = data[0];
    if (kind === VIDEO_KEY && stream.avc) data = completeKeyframe(stream, data);
    for (const v of stream.viewers) sendMedia(v, kind, data);
  });

  ws.on('close', () => {
    clearTimeout(helloTimer);
    if (!stream) return;
    streams.delete(id);
    console.log(`- ${stream.name} parou de transmitir`);
    stream.announcement.then((msg) => bot.finish(msg, stream.name)).catch(() => {});
    for (const v of stream.viewers) v.close(4000, 'fim');
  });
}

async function onWatch(ws, id, params, ip) {
  const scopes = await viewerScopes(params.get('instance'), params.get('sala'), ip);
  const stream = streams.get(id);
  if (ws.readyState !== ws.OPEN) return;
  // Sem permissão responde igual a "não existe": não dá para descobrir quem transmite em outro servidor.
  if (!stream || !canSee(stream, scopes)) return ws.close(4004, 'não encontrado');
  ws.needKey = true;
  stream.viewers.add(ws);
  sendViewers(stream);
  if (stream.config) ws.send(stream.config);
  ws.on('close', () => {
    stream.viewers.delete(ws);
    sendViewers(stream);
  });
  // O espectador manda: apontar um ponto da tela (x, y de 0 a 1 sobre o vídeo), repassado a todos,
  // e diagnóstico quando fica sem imagem (vai só para o log, no máximo 5 por espectador).
  let lastPing = 0;
  let diags = 0;
  ws.on('message', (data, isBinary) => {
    if (isBinary || data.length > 800) return;
    let msg;
    try {
      msg = JSON.parse(data);
    } catch {
      return;
    }
    if (msg?.type === 'diag' && typeof msg.text === 'string') {
      // Sem caracteres de controle: quem assiste não consegue forjar linhas no log.
      if (++diags <= 5) console.log(`  espectador de ${stream.name}: ${msg.text.slice(0, 600).replace(/[\x00-\x1f\x7f-\x9f]/g, ' ')}`);
      return;
    }
    // Este espectador não decodifica H.264 (Discord sem o codec): pede ao laele viewer para trocar para VP8.
    if (msg?.type === 'sem-h264') {
      if (stream.avc && !stream.askedVp8) {
        stream.askedVp8 = true;
        console.log(`  ${stream.name}: um espectador não consegue ver H.264, pedindo VP8`);
        send(stream.publisher, { type: 'evitar-h264' });
      }
      return;
    }
    if (Date.now() - lastPing < 150) return;
    lastPing = Date.now();
    const { x, y, hue } = msg ?? {};
    const ok = (n, max) => typeof n === 'number' && n >= 0 && n <= max;
    if (msg?.type !== 'ping' || !ok(x, 1) || !ok(y, 1) || !Number.isInteger(hue) || !ok(hue, 359)) return;
    const ping = JSON.stringify({ type: 'ping', x, y, hue });
    for (const v of stream.viewers) if (v.readyState === v.OPEN) v.send(ping);
  });
}

/* ---------- acesso remoto ---------- */

// O laele viewer liga o modo "Acesso remoto" e recebe um código de 9 números. Quem digita o código no site
// (/acesso) vê a tela do PC e controla mouse, teclado e controle. Um controlador por vez; nada disso aparece na
// lista de transmissões. Quem controla manda texto (JSON) e o relay repassa ao laele viewer sem mexer:
//   hello  { type: 'hello', code, modo: 'jogo' | 'normal', largura, altura, fps }  (primeira mensagem)
//   in     { type: 'in', e: [...] }   eventos de entrada (o laele viewer confere cada um)
//   tela   { type: 'tela', largura, altura }   a janela mudou de tamanho (modo normal)
//   chave  { type: 'chave' }   pede um quadro-chave
// O laele viewer manda a mídia no formato de sempre, "config" e avisos ({ type: 'aviso', ... }) para quem controla.
const remotes = new Map(); // código -> { name, owner, host, client, config, avc, paramSets }
export const newRemoteCode = () => String(randomInt(0, 1_000_000_000)).padStart(9, '0');
// "123 456 789", "123-456-789" e "123456789" são o mesmo código.
export const normRemoteCode = (s) => {
  const code = String(s ?? '').replace(/\D/g, '');
  return code.length === 9 ? code : null;
};
// 9 números = 1 bilhão de códigos: 10 erros por IP a cada 10 min não dão para chutar.
const wrongRemoteCodes = limiter(10);
const REMOTE_MSG = new Set(['in', 'tela', 'chave']);
const okSize = (n, min, max) => Number.isInteger(n) && n >= min && n <= max;

function onRemoteHost(ws, ip) {
  let code = null;
  let remote = null;
  const helloTimer = setTimeout(() => ws.close(4001, 'sem hello'), 5000);
  let helloSeen = false;
  // Código fixo: o laele viewer pede o dele (9 números, sorteados lá). Ocupado por outro PC: sorteia outro.
  const freshCode = (wanted) => {
    code = normRemoteCode(wanted);
    if (!code || remotes.has(code)) do code = newRemoteCode(); while (remotes.has(code));
    remotes.set(code, remote);
    return code;
  };
  ws.on('message', async (data, isBinary) => {
    if (!remote) {
      if (helloSeen) return;
      helloSeen = true;
      clearTimeout(helloTimer);
      let hello;
      try {
        hello = JSON.parse(data);
      } catch {
        return ws.close(4002, 'hello inválido');
      }
      const who = await checkPublisher(ws, ip, hello);
      if (!who) return;
      // Um acesso remoto por conta (ou por nome, sem login do Discord).
      if ([...remotes.values()].some((r) => (who.owner ? r.owner === who.owner : sameName(r.name, who.name)))) {
        return send(ws, { type: 'error', code: 'conta' }), ws.close(4009, 'acesso remoto já ligado');
      }
      remote = { name: who.name, owner: who.owner, host: ws, client: null, config: null };
      freshCode(hello.code);
      console.log(`+ ${who.name} ligou o acesso remoto`);
      return send(ws, { type: 'ok', code });
    }
    if (isBinary) {
      const kind = data[0];
      if (kind === VIDEO_KEY && remote.avc) data = completeKeyframe(remote, data);
      return sendMedia(remote.client, kind, data);
    }
    if (data.length > 4096) return;
    let msg;
    try {
      msg = JSON.parse(data);
    } catch {
      return;
    }
    if (msg?.type === 'config') {
      remote.config = String(data);
      remote.avc = String(msg.video?.codec).startsWith('avc1');
      remote.paramSets = null;
      if (remote.client) remote.client.needKey = true;
      return remote.client?.send(remote.config);
    }
    // Código novo: quem estava controlando sai e o antigo deixa de valer.
    if (msg?.type === 'novo-codigo') {
      remotes.delete(code);
      remote.client?.close(4001, 'código trocado');
      return send(ws, { type: 'codigo', code: freshCode(msg.code) });
    }
    if (msg?.type === 'aviso' && remote.client) remote.client.send(String(data));
  });
  ws.on('close', () => {
    clearTimeout(helloTimer);
    if (!remote) return;
    remotes.delete(code);
    remote.client?.close(4000, 'fim');
    console.log(`- ${remote.name} desligou o acesso remoto`);
  });
}

function onRemoteJoin(ws, ip) {
  let remote = null;
  const helloTimer = setTimeout(() => ws.close(4001, 'sem hello'), 5000);
  ws.on('message', (data, isBinary) => {
    if (isBinary || data.length > 2048) return;
    let msg;
    try {
      msg = JSON.parse(data);
    } catch {
      return;
    }
    if (!remote) {
      if (msg?.type !== 'hello') return;
      clearTimeout(helloTimer);
      const key = ipKey(ip);
      if (wrongRemoteCodes.left(key) <= 0) return send(ws, { type: 'error', code: 'bloqueado' }), ws.close(4003, 'bloqueado');
      const found = remotes.get(normRemoteCode(msg.code));
      if (!found) {
        wrongRemoteCodes.hit(key);
        return send(ws, { type: 'error', code: 'codigo' }), ws.close(4004, 'código');
      }
      const modo = msg.modo === 'jogo' ? 'jogo' : 'normal';
      const { largura, altura } = msg;
      const fps = msg.fps === 60 ? 60 : 30;
      if (!okSize(largura, 320, 7680) || !okSize(altura, 240, 4320)) return ws.close(4002, 'tamanho');
      if (found.client) return send(ws, { type: 'error', code: 'ocupado' }), ws.close(4009, 'ocupado');
      remote = found;
      remote.client = ws;
      ws.needKey = true;
      console.log(`  acesso remoto de ${remote.name}: alguém conectou (${modo}, ${largura}x${altura} ${fps} fps)`);
      send(remote.host, { type: 'cliente', modo, largura, altura, fps });
      send(ws, { type: 'ok', name: remote.name });
      if (remote.config) ws.send(remote.config);
      return;
    }
    if (!REMOTE_MSG.has(msg?.type)) return;
    // Laele viewer engasgado: entrada velha não serve para nada (o mouse andaria sozinho depois).
    if (remote.host.readyState !== remote.host.OPEN || remote.host.bufferedAmount > 256 * 1024) return;
    remote.host.send(String(data));
  });
  ws.on('close', () => {
    clearTimeout(helloTimer);
    if (remote?.client !== ws) return;
    remote.client = null;
    send(remote.host, { type: 'cliente-saiu' });
    console.log(`  acesso remoto de ${remote.name}: desconectou`);
  });
}

const handler = (req, res) => {
  const url = new URL(req.url, 'http://relay');
  if (req.method === 'GET' && url.pathname === '/streams') {
    const tela = String(req.headers['x-tela'] ?? '');
    if (/^\d{1,5}x\d{1,5}( [a-z0-9-]{1,12})?$/.test(tela)) console.log(`  atividade: área de ${tela}`);
    const room = normRoom(url.searchParams.get('sala'));
    return viewerScopes(url.searchParams.get('instance'), room, clientIp(req)).then((scopes) => {
      if (!scopes) return res.writeHead(403).end();
      const me = sessionUser(req.headers['x-session']);
      const list = [...streams]
        .filter(([, s]) => s.config && canSee(s, scopes))
        .map(([id, s]) => ({ id, name: s.name, viewers: s.viewers.size, avatar: !!s.avatar, mine: !!me && s.owner === me }));
      // sala: o código digitado vale (true), não vale (false) ou nenhum foi digitado (null).
      const sala = room && scopes !== 'tudo' ? scopes.has(`r:${room}`) : null;
      res.writeHead(200, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' });
      res.end(JSON.stringify({ streams: list, sala }));
    });
  }
  // O relay tem login do Discord? (e o id do app, para o laele viewer pedir a autorização)
  if (req.method === 'GET' && url.pathname === '/auth/config') {
    res.writeHead(200, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' });
    return res.end(JSON.stringify({ discord: discordLogin(), clientId: bot.applicationId() ?? null }));
  }
  if (req.method === 'POST' && url.pathname === '/auth/discord') return onDiscordCode(req, res);
  if (req.method === 'GET' && url.pathname.startsWith('/avatar/')) {
    const stream = streams.get(url.pathname.slice(8));
    return viewerScopes(url.searchParams.get('instance'), url.searchParams.get('sala'), clientIp(req)).then((scopes) => {
      if (!stream?.avatar || !canSee(stream, scopes)) return res.writeHead(404).end();
      res.writeHead(200, { 'Content-Type': stream.avatar.type, 'Cache-Control': 'private, max-age=300' }).end(stream.avatar.body);
    });
  }
  // Nome no servidor do dono da sessão (a sessão assinada basta).
  if (req.method === 'GET' && url.pathname === '/me') {
    const userId = sessionUser(req.headers['x-session']);
    if (!userId) return res.writeHead(403).end();
    return discord.member(userId).then((who) => {
      if (!who) return res.writeHead(404).end();
      res.writeHead(200, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' });
      res.end(JSON.stringify({ name: who.name }));
    }, () => res.writeHead(502).end());
  }
  if (STATIC_DIR && req.method === 'GET') return serveStatic(req, res);
  res.writeHead(404).end();
};
export const server = TLS ? createHttps(TLS, handler) : createHttp(handler);

const TYPES = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript', '.css': 'text/css', '.woff2': 'font/woff2', '.svg': 'image/svg+xml', '.png': 'image/png', '.ico': 'image/x-icon' };
function serveStatic(req, res) {
  const { pathname } = new URL(req.url, 'http://relay');
  let file;
  try {
    // /acesso: a página do acesso remoto (acesso.html).
    file = join(STATIC_DIR, decodeURIComponent(pathname === '/' ? '/index.html' : pathname === '/acesso' ? '/acesso.html' : pathname));
  } catch {
    return res.writeHead(400).end();
  }
  // join resolve "..": o que sair da pasta é recusado.
  if (!file.startsWith(join(STATIC_DIR, '/'))) return res.writeHead(404).end();
  let body;
  try {
    body = readFileSync(file);
  } catch {
    return res.writeHead(404).end();
  }
  // Arquivos em /assets têm hash no nome: podem ficar em cache.
  const cache = pathname.startsWith('/assets/') ? 'public, max-age=31536000, immutable' : 'no-cache';
  res.writeHead(200, { 'Content-Type': TYPES[extname(file)] ?? 'application/octet-stream', 'Cache-Control': cache }).end(body);
}

const wss = new WebSocketServer({ noServer: true, maxPayload: 8 * 1024 * 1024 });
server.on('upgrade', (req, socket, head) => {
  const { pathname, searchParams } = new URL(req.url, 'http://relay');
  const watch = pathname.match(/^\/ws\/watch\/([A-Za-z0-9_-]+)$/);
  const remote = { '/ws/remote/host': onRemoteHost, '/ws/remote/join': onRemoteJoin }[pathname];
  if (pathname !== '/ws/publish' && !watch && !remote) return socket.destroy();
  wss.handleUpgrade(req, socket, head, (ws) => {
    if (watch) onWatch(ws, watch[1], searchParams, clientIp(req));
    else (remote ?? onPublish)(ws, clientIp(req));
  });
});

server.listen(PORT, HOST, () => console.log(`Relay ouvindo em ${TLS ? 'https' : 'http'}://${HOST}:${server.address().port}`));
