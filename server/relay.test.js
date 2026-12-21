// Teste do relay: senha (e bloqueio), modo Discord com senha, limite por IP, nome único, repasse de quadros, quadro-chave para quem entra no meio,
// contagem de quem assiste e apontar na tela.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import WebSocket from 'ws';

const dir = mkdtempSync(join(tmpdir(), 'relay-'));
process.env.PASSWORD_FILE = join(dir, 'senha.txt');
writeFileSync(process.env.PASSWORD_FILE, 'Senha:\nsegredo\n');
process.env.PORT = '0';
process.env.DISCORD_BOT_TOKEN = ''; // teste sem conectar ao Discord
process.env.DISCORD_CLIENT_SECRET = 'segredo-de-teste'; // assina as sessões (o login fica desligado sem o bot)
const { server, discord: fakeDiscord, makeSession, sessionUser, viewerScopes, canSee, normRoom, ipKey, completeKeyframe, normRemoteCode } = await import('./relay.js');
await once(server, 'listening');
const base = `ws://127.0.0.1:${server.address().port}`;

const nextMsg = (ws) => once(ws, 'message').then(([d, bin]) => (bin ? d : JSON.parse(d)));
async function publisher(name, password = 'segredo', headers = {}, extra = {}) {
  const ws = new WebSocket(`${base}/ws/publish`, { headers });
  await once(ws, 'open');
  ws.send(JSON.stringify({ name, password, ...extra }));
  return { ws, reply: await nextMsg(ws) };
}
const frame = (kind, byte) => Buffer.from([kind, 0, 0, 0, 0, 0, 0, 0, 0, byte]);

// senha errada
assert.equal((await publisher('Ana', 'errada')).reply.code, 'senha');

// publica e repassa config
const juan = await publisher('Júlia');
assert.equal(juan.reply.type, 'ok');
// fora de call (aqui, sem login do Discord) a transmissão ganha código de sala
assert.match(juan.reply.room, /^[A-Z2-9]{3}-[A-Z2-9]{3}$/);
const room = normRoom(juan.reply.room);
juan.ws.send(JSON.stringify({ type: 'config', video: { codec: 'vp8' } }));
await new Promise((r) => setTimeout(r, 50));

// nome repetido (sem acento/maiúscula) é recusado
assert.equal((await publisher(' JULIA ')).reply.code, 'nome');

// lista (relay sem bot: não há como conferir a sessão, aparece tudo)
const { streams: list } = await (await fetch(`http://127.0.0.1:${server.address().port}/streams`)).json();
assert.deepEqual(list.map((s) => s.name), ['Júlia']);

// a lista marca a transmissão de quem pergunta (mesma conta do Discord vinculada no laele viewer)
{
  const ws = new WebSocket(`${base}/ws/publish`);
  await once(ws, 'open');
  ws.send(JSON.stringify({ name: 'Bia', password: 'segredo', session: makeSession('42') }));
  await nextMsg(ws);
  ws.send(JSON.stringify({ type: 'config', video: { codec: 'vp8' } }));
  await new Promise((r) => setTimeout(r, 50));
  const mine = async (session) => {
    const r = await fetch(`http://127.0.0.1:${server.address().port}/streams`, { headers: session ? { 'X-Session': session } : {} });
    return Object.fromEntries((await r.json()).streams.map((s) => [s.name, s.mine]));
  };
  assert.deepEqual(await mine(makeSession('42')), { Júlia: false, Bia: true });
  assert.deepEqual(await mine(makeSession('7')), { Júlia: false, Bia: false });
  assert.deepEqual(await mine('42.forjada'), { Júlia: false, Bia: false });
  assert.deepEqual(await mine(null), { Júlia: false, Bia: false });
  ws.close();
  await new Promise((r) => setTimeout(r, 50));
}

// quem pode assistir, com o Discord de mentira: sessão desconhecida não vê nada; no servidor vê o servidor;
// código certo vê a sala; depois de 10 códigos errados nem o certo é testado
const discord = async (id) => ({ 'i-servidor': { guildId: '1' }, 'i-grupo': { guildId: null } })[id] ?? null;
const scopesOf = (inst, sala, ip = '10.0.0.1') => viewerScopes(inst, sala, ip, discord);
assert.equal(normRoom(' k7p-29q '), 'K7P29Q');
assert.equal(await scopesOf('i-nao-existe', null), null);
assert.equal(await scopesOf(undefined, null), null);
assert.equal(await scopesOf('sem-formato', null), null);
assert.deepEqual([...(await scopesOf('i-servidor', null))], ['g:1']);
assert.equal(canSee({ scope: 'g:1' }, await scopesOf('i-servidor', null)), true);
assert.equal(canSee({ scope: 'g:2' }, await scopesOf('i-servidor', null)), false);
assert.deepEqual([...(await scopesOf('i-grupo', room.toLowerCase()))], [`r:${room}`]);
for (let i = 0; i < 10; i++) await scopesOf('i-grupo', `ZZZZZ${'ABCDEFGHJK'[i]}`);
assert.deepEqual([...(await scopesOf('i-grupo', room))], []); // este IP nesta sessão gastou a cota
assert.deepEqual([...(await scopesOf('i-grupo', room, '10.0.0.2'))], [`r:${room}`]); // outro IP na mesma sessão: não
assert.deepEqual([...(await scopesOf('i-servidor', room))], ['g:1', `r:${room}`]); // mesmo IP em outra sessão: não
// muitos IPs na mesma sessão: no máximo 50 códigos errados por sessão
for (let i = 0; i < 60; i++) await scopesOf('i-servidor', 'YYYYYY', `10.1.0.${i}`);
assert.deepEqual([...(await scopesOf('i-servidor', room, '10.2.0.1'))], ['g:1']);
// IPv6 conta pela faixa /64
assert.equal(ipKey('2804:14c:5b:8a12:1:2:3:4'), '2804:14c:5b:8a12::/64');
assert.equal(ipKey('2804:14c::1'), '2804:14c:0:0::/64');
assert.equal(ipKey('::ffff:1.2.3.4'), '::ffff:1.2.3.4');
assert.equal(ipKey('1.2.3.4'), '1.2.3.4');
// cada IP confere no máximo 30 sessões novas a cada 10 min (sessões inventadas não gastam o bot)
let asked = 0;
const counting = async () => (asked++, null);
for (let i = 0; i < 40; i++) await viewerScopes(`i-x${i}`, null, `2001:db8:0:1::${i}`, counting);
assert.equal(asked, 30); // trocar o fim do IPv6 não dá cota nova
assert.equal(canSee({ scope: 'g:1' }, null), false);

// espectador recebe config, ignora delta até chegar quadro-chave; quem transmite fica sabendo que tem 1 assistindo
const countMsg = nextMsg(juan.ws);
const viewer = new WebSocket(`${base}/ws/watch/${list[0].id}`);
const firstMsg = nextMsg(viewer); // o relay manda a config logo na conexão
assert.equal((await firstMsg).video.codec, 'vp8');
assert.deepEqual(await countMsg, { type: 'viewers', count: 1 });
const { streams: listed } = await (await fetch(`http://127.0.0.1:${server.address().port}/streams`)).json();
assert.equal(listed[0].viewers, 1);
const got = [];
viewer.on('message', (d, bin) => bin && got.push(d[9]));
juan.ws.send(frame(1, 1)); // delta antes do chave: descartado
juan.ws.send(frame(2, 2)); // áudio passa
juan.ws.send(frame(0, 3)); // chave
juan.ws.send(frame(1, 4)); // delta depois do chave
await new Promise((r) => setTimeout(r, 100));
assert.deepEqual(got, [2, 3, 4]);

// espectador sem H.264: o relay pede VP8 ao laele viewer (só com H.264 no ar, uma vez)
juan.ws.send(JSON.stringify({ type: 'config', video: { codec: 'avc1.64002A' } }));
await nextMsg(viewer);
const askedVp8 = nextMsg(juan.ws);
viewer.send(JSON.stringify({ type: 'sem-h264' }));
assert.deepEqual(await askedVp8, { type: 'evitar-h264' });

// apontar na tela: repassado a todos os espectadores; fora de 0..1 é ignorado
const pings = [];
viewer.on('message', (d, bin) => !bin && pings.push(JSON.parse(d)));
viewer.send(JSON.stringify({ type: 'ping', x: 2, y: 0.5, hue: 10 }));
await new Promise((r) => setTimeout(r, 200));
viewer.send(JSON.stringify({ type: 'ping', x: 0.25, y: 0.5, hue: 10 }));
await new Promise((r) => setTimeout(r, 100));
assert.deepEqual(pings, [{ type: 'ping', x: 0.25, y: 0.5, hue: 10 }]);

// sem bot no ar não há login do Discord: vale o nome digitado
const http = `http://127.0.0.1:${server.address().port}`;
assert.deepEqual(await (await fetch(`${http}/auth/config`)).json(), { discord: false, clientId: null });
assert.equal((await fetch(`${http}/auth/discord`, { method: 'POST', body: '{"code":"x"}' })).status, 503);

// "quem sou eu" exige uma sessão válida
assert.equal((await fetch(`${http}/me`)).status, 403);
assert.equal((await fetch(`${http}/me`, { headers: { 'X-Session': 'x' } })).status, 403);

// sessão assinada: aceita a própria, recusa id trocado ou assinatura mexida
const session = makeSession('123456789012345678');
assert.equal(sessionUser(session), '123456789012345678');
assert.equal(sessionUser(session.replace('123', '124')), null);
assert.equal(sessionUser(`${session}x`), null);
assert.equal(sessionUser(undefined), null);

// H.264: quadro-chave sem SPS/PPS recebe os do último que tinha (depois do AUD)
const nal = (type, ...rest) => [0, 0, 0, 1, type, ...rest];
const msgOf = (...bytes) => Buffer.from([0, 0, 0, 0, 0, 0, 0, 0, 0, ...bytes]);
const h264 = { name: 'x' };
const full = msgOf(...nal(9, 0xf0), ...nal(0x67, 1, 2), ...nal(0x68, 3), ...nal(0x65, 4, 5));
assert.equal(completeKeyframe(h264, full), full);
const bare = msgOf(...nal(9, 0xf0), ...nal(0x65, 6));
assert.deepEqual(completeKeyframe(h264, bare), msgOf(...nal(9, 0xf0), ...nal(0x67, 1, 2), ...nal(0x68, 3), ...nal(0x65, 6)));
assert.equal(completeKeyframe({ name: 'y' }, bare), bare); // sem SPS guardado: passa como veio

// fim da transmissão fecha o espectador e libera o nome
juan.ws.close();
const [code] = await once(viewer, 'close');
assert.equal(code, 4000);
assert.equal((await publisher('julia')).reply.type, 'ok');

// acesso remoto: o laele viewer recebe um código de 9 números; quem digita no site controla. Um por vez.
{
  const host = new WebSocket(`${base}/ws/remote/host`);
  await once(host, 'open');
  host.send(JSON.stringify({ name: 'Rita', password: 'segredo' }));
  const ok = await nextMsg(host);
  assert.equal(ok.type, 'ok');
  assert.match(ok.code, /^\d{9}$/);
  assert.equal(normRemoteCode(`${ok.code.slice(0, 3)} ${ok.code.slice(3, 6)}-${ok.code.slice(6)}`), ok.code);
  assert.equal(normRemoteCode('12345678'), null);
  // não aparece na lista de transmissões
  const { streams: all } = await (await fetch(`http://127.0.0.1:${server.address().port}/streams`)).json();
  assert.ok(!all.some((s) => s.name === 'Rita'));
  // código fixo: o laele viewer pede o dele; ocupado, sorteia outro
  {
    const fixo = new WebSocket(`${base}/ws/remote/host`);
    await once(fixo, 'open');
    fixo.send(JSON.stringify({ name: 'Fixo', password: 'segredo', code: '123 456 789' }));
    assert.equal((await nextMsg(fixo)).code, '123456789');
    const outro = new WebSocket(`${base}/ws/remote/host`);
    await once(outro, 'open');
    outro.send(JSON.stringify({ name: 'Outro', password: 'segredo', code: '123456789' }));
    const dele = (await nextMsg(outro)).code;
    assert.match(dele, /^\d{9}$/);
    assert.notEqual(dele, '123456789');
    outro.send(JSON.stringify({ type: 'novo-codigo', code: '987654321' }));
    assert.deepEqual(await nextMsg(outro), { type: 'codigo', code: '987654321' });
    fixo.close();
    outro.close();
    await new Promise((r) => setTimeout(r, 50));
  }
  // o mesmo nome não liga dois acessos remotos
  {
    const again = new WebSocket(`${base}/ws/remote/host`);
    await once(again, 'open');
    again.send(JSON.stringify({ name: 'rita', password: 'segredo' }));
    assert.equal((await nextMsg(again)).code, 'conta');
  }
  // Fila de mensagens de texto: o "ok" e a config chegam juntas (once perderia a segunda).
  const join = async (code, ip = '5.5.5.5', extra = {}) => {
    const ws = new WebSocket(`${base}/ws/remote/join`, { headers: { 'X-Forwarded-For': ip } });
    const texts = [];
    let wake = null;
    ws.on('message', (d, bin) => !bin && (texts.push(JSON.parse(d)), wake?.()));
    ws.next = async () => {
      while (!texts.length) await new Promise((r) => (wake = r));
      return texts.shift();
    };
    await once(ws, 'open');
    ws.send(JSON.stringify({ type: 'hello', code, modo: 'jogo', largura: 1920, altura: 1080, fps: 60, ...extra }));
    return { ws, reply: await ws.next() };
  };
  assert.equal((await join(ok.code === '000000000' ? '000000001' : '000000000')).reply.code, 'codigo');
  host.send(JSON.stringify({ type: 'config', video: { codec: 'vp8' } }));
  host.send(frame(0, 1)); // vídeo sem ninguém conectado: descartado (antes derrubava o relay)
  await new Promise((r) => setTimeout(r, 50));
  const toHost = nextMsg(host);
  const ctl = await join(ok.code.replace(/(\d{3})(?=\d)/g, '$1 '));
  assert.deepEqual(ctl.reply, { type: 'ok', name: 'Rita' });
  assert.deepEqual(await toHost, { type: 'cliente', modo: 'jogo', largura: 1920, altura: 1080, fps: 60 });
  assert.equal((await ctl.ws.next()).video.codec, 'vp8'); // config guardada chega logo
  // um controlador por vez
  assert.equal((await join(ok.code, '5.5.5.6')).reply.code, 'ocupado');
  // entrada vai ao laele viewer como veio; outros tipos não passam
  const inputs = [];
  host.on('message', (d, bin) => !bin && inputs.push(JSON.parse(d)));
  ctl.ws.send(JSON.stringify({ type: 'hack', x: 1 }));
  ctl.ws.send(JSON.stringify({ type: 'in', e: [{ t: 'm', x: 0.5, y: 0.5 }] }));
  // mídia: delta antes do quadro-chave é descartado
  const media = [];
  ctl.ws.on('message', (d, bin) => bin && media.push(d[9]));
  host.send(frame(1, 1));
  host.send(frame(0, 2));
  host.send(frame(2, 3));
  await new Promise((r) => setTimeout(r, 100));
  assert.deepEqual(inputs, [{ type: 'in', e: [{ t: 'm', x: 0.5, y: 0.5 }] }]);
  assert.deepEqual(media, [2, 3]);
  // quem controla saiu: o laele viewer fica sabendo
  ctl.ws.close();
  await new Promise((r) => setTimeout(r, 100));
  assert.deepEqual(inputs.at(-1), { type: 'cliente-saiu' });
  // código novo: o antigo deixa de valer
  host.send(JSON.stringify({ type: 'novo-codigo' }));
  await new Promise((r) => setTimeout(r, 100));
  const fresh = inputs.at(-1);
  assert.equal(fresh.type, 'codigo');
  assert.notEqual(fresh.code, ok.code);
  assert.equal((await join(ok.code, '5.5.5.7')).reply.code, 'codigo');
  // 10 códigos errados por IP: bloqueado até com o certo; outro IP entra
  for (let i = 0; i < 10; i++) assert.equal((await join('111111111', '5.5.5.8')).reply.code, 'codigo');
  assert.equal((await join(fresh.code, '5.5.5.8')).reply.code, 'bloqueado');
  const last = await join(fresh.code, '5.5.5.9', { modo: 'normal', fps: 30, largura: 1280, altura: 720 });
  assert.equal(last.reply.type, 'ok');
  // o laele viewer desligou: quem controla sai com 4000
  host.close();
  assert.equal((await once(last.ws, 'close'))[0], 4000);
}

// 5 senhas erradas seguidas bloqueiam o IP, até com a senha certa (acertar zera a contagem)
for (let i = 0; i < 4; i++) assert.equal((await publisher('Bia', 'errada')).reply.code, 'senha');
assert.equal((await publisher('Bia', 'errada')).reply.code, 'bloqueado');
assert.equal((await publisher('Bia')).reply.code, 'bloqueado');

// atrás do nginx (conexão interna) o IP é o último X-Forwarded-For: quem errou a senha não bloqueia os outros
const fwd = (ip, pass = 'errada') => publisher('Caio', pass, { 'X-Forwarded-For': ip }).then(({ ws, reply }) => (ws.close(), reply.code ?? reply.type));
for (let i = 0; i < 5; i++) await fwd('1.1.1.1, 9.9.9.9');
assert.equal(await fwd('9.9.9.9', 'segredo'), 'bloqueado');
assert.equal(await fwd('9.9.9.9, 8.8.8.8', 'segredo'), 'ok'); // só o último IP conta
await new Promise((r) => setTimeout(r, 50));

// modo Discord (Discord de mentira): sessão + senha (viaDiscord manda a senha certa por padrão)
fakeDiscord.login = () => true;
const contas = { 42: { name: 'Bia', channel: null, avatar: null }, 43: { name: 'Davi', channel: null, avatar: null } };
fakeDiscord.member = async (id) => contas[id] ?? null;
const viaDiscord = (hello, ip = '7.7.7.7') => publisher(undefined, undefined, { 'X-Forwarded-For': ip }, hello);
const bia = await viaDiscord({ session: makeSession('42') });
assert.equal(bia.reply.type, 'ok');
assert.match(bia.reply.room, /^[A-Z2-9]{3}-[A-Z2-9]{3}$/); // fora de call: código de sala
// com senha configurada, a sessão sozinha não basta
assert.equal((await viaDiscord({ session: makeSession('43'), password: 'errada' })).reply.code, 'senha');
assert.equal((await viaDiscord({ session: makeSession('43') })).reply.type, 'ok');
// a mesma conta não abre duas transmissões, nem com o apelido de outro servidor
contas[42].name = 'Bia no outro servidor';
assert.equal((await viaDiscord({ session: makeSession('42') })).reply.code, 'conta');
assert.equal((await viaDiscord({ name: 'Eva', password: 'segredo' })).reply.code, 'sessao'); // nome digitado não vale
assert.equal((await viaDiscord({ session: makeSession('99') })).reply.code, 'discord'); // fora dos servidores do bot
// /me só com a sessão
const meOf = (session) => fetch(`${http}/me`, { headers: { 'X-Session': session } });
assert.deepEqual(await (await meOf(makeSession('43'))).json(), { name: 'Davi' });
assert.equal((await meOf('43.forjada')).status, 403);
assert.equal((await meOf(makeSession('99'))).status, 404);
// limite de 30 tentativas de transmitir por IP a cada 10 min
for (let i = 0; i < 30; i++) assert.equal((await viaDiscord({ session: 'x' }, '6.6.6.6')).reply.code, 'sessao');
assert.equal((await viaDiscord({ session: makeSession('43') }, '6.6.6.6')).reply.code, 'limite');
assert.equal((await viaDiscord({ session: 'x' }, '6.6.6.7')).reply.code, 'sessao'); // outro IP não

console.log('relay ok');
process.exit(0);
