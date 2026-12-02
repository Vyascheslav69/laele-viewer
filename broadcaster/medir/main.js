// Medição repetível do laele viewer: CPU, GPU e memória do app, atraso de ponta a ponta e quadros perdidos.
// Uso (na pasta broadcaster):  npx electron medir --res 1080 --fps 60 --segundos 30 --rotulo antes
//   --mudo  padrão sem som (a captura de som não recebe nada; separa o custo do som)
//   --app <executável>  mede um laele viewer instalado em vez do código desta pasta.
//   --publicador <executável>  mede outro programa que transmite sozinho (ex.: spike/captura-windows); ele recebe
//     --servidor <ws://.../ws/publish> --janela "laele medir" --res --fps. Sem DevTools: as etapas ficam sem "até enviar".
// Sobe um relay local de teste (porta 8790, sem bot), abre o padrão de teste em tela cheia na tela principal, abre o
// laele viewer com dados num diretório temporário (não mexe na conta vinculada de verdade), escolhe o padrão,
// a qualidade e clica em Transmitir pelo DevTools (o app não muda nada para ser medido) e assiste como a atividade.
// Resultado no terminal e em medir/resultados.jsonl.
const { app, BrowserWindow, ipcMain, screen } = require('electron');
const { spawn, execFileSync } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');

const arg = (name, def) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : def;
};
const RES = arg('res', '1080');
const FPS = arg('fps', '30');
const SECONDS = Number(arg('segundos', 30));
const WARMUP = Number(arg('aquecimento', 8));
const LABEL = arg('rotulo', '');
const APP = arg('app', null);
const PUBLISHER = arg('publicador', null);
const PORT = 8790;
const CDP = 9333;
const RELAY = `http://127.0.0.1:${PORT}`;
const BROADCASTER = path.join(__dirname, '..');
const children = [];

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
function quit(code) {
  for (const c of children) c.kill();
  app.exit(code);
}
const fail = (msg) => (console.error(`medição falhou: ${msg}`), quit(1));

/* ---------- uso de CPU, memória e GPU da árvore de processos do laele viewer ---------- */

// Windows: contadores de desempenho (CPU como no Gerenciador de Tarefas, memória privada, GPU por mecanismo).
const WIN_SAMPLER = String.raw`
param([int]$root, [double]$secs)
$cores = [Environment]::ProcessorCount
$sw = [Diagnostics.Stopwatch]::StartNew()
while ($sw.Elapsed.TotalSeconds -lt $secs) {
  $all = Get-CimInstance Win32_Process -Property ProcessId,ParentProcessId
  $tree = @{ $root = 1 }
  do { $added = $false; foreach ($p in $all) { if ($tree.ContainsKey([int]$p.ParentProcessId) -and -not $tree.ContainsKey([int]$p.ProcessId)) { $tree[[int]$p.ProcessId] = 1; $added = $true } } } while ($added)
  $perf = @(Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | Where-Object { $tree.ContainsKey([int]$_.IDProcess) })
  # CPU pelo tempo de processador acumulado (o contador formatado é inteiro por processo e zera processos leves).
  $t = $sw.Elapsed.TotalSeconds
  $tot = (@(Get-Process -Id @($tree.Keys) -ErrorAction SilentlyContinue) | ForEach-Object { $_.TotalProcessorTime.TotalSeconds } | Measure-Object -Sum).Sum
  $cpu = if ($null -ne $prevTot) { [Math]::Max(0.0, ($tot - $prevTot) / ($t - $prevT) / $cores * 100) } else { 0 }
  $prevTot = $tot; $prevT = $t
  $mem = ($perf | Measure-Object WorkingSetPrivate -Sum).Sum / 1MB
  $byType = @{}
  foreach ($e in Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine) {
    if ($e.Name -match '^pid_(\d+)_.*engtype_(.+)$' -and $tree.ContainsKey([int]$Matches[1])) { $byType[$Matches[2]] += [double]$e.UtilizationPercentage }
  }
  $gpu = 0; $enc = 0
  foreach ($k in $byType.Keys) { if ($byType[$k] -gt $gpu) { $gpu = $byType[$k] }; if ($k -match 'VideoEncode') { $enc += $byType[$k] } }
  [Console]::Out.WriteLine((@{ cpu = $cpu; mem = $mem; gpu = $gpu; enc = $enc } | ConvertTo-Json -Compress))
  Start-Sleep -Milliseconds 500
}`;

function sampleWindows(root, secs) {
  return new Promise((resolve) => {
    const script = path.join(os.tmpdir(), 'laele-medir.ps1');
    fs.writeFileSync(script, WIN_SAMPLER);
    const ps = spawn('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', script, String(root), String(secs)], { windowsHide: true });
    children.push(ps);
    let out = '';
    ps.stdout.on('data', (d) => (out += d));
    ps.on('exit', () => resolve(out.trim().split(/\r?\n/).filter(Boolean).map((l) => JSON.parse(l)).slice(1))); // 1ª amostra sem base
  });
}

// Mac/Linux: ps (tempo de CPU acumulado e memória residente). GPU: sem contador por processo, fica "n/d".
// shortcut: memória é RSS (inclui bibliotecas compartilhadas), não a privada; serve para comparar antes/depois na mesma máquina.
async function sampleUnix(root, secs) {
  const cpuSecs = (t) => t.replace(/^(\d+)-/, (_, d) => `${d * 24}:`).split(':').reduce((acc, v) => acc * 60 + Number(v), 0);
  const read = () => {
    const rows = execFileSync('ps', ['-A', '-o', 'pid=,ppid=,rss=,time=']).toString().trim().split('\n').map((l) => l.trim().split(/\s+/));
    const tree = new Set([root]);
    for (let added = true; added; ) {
      added = false;
      for (const [pid, ppid] of rows) if (tree.has(+ppid) && !tree.has(+pid)) tree.add(+pid), (added = true);
    }
    const mine = rows.filter(([pid]) => tree.has(+pid));
    return { at: Date.now(), cpu: mine.reduce((s, r) => s + cpuSecs(r[3]), 0), mem: mine.reduce((s, r) => s + +r[2], 0) / 1024 };
  };
  const samples = [];
  let prev = read();
  const end = Date.now() + secs * 1000;
  while (Date.now() < end) {
    await sleep(1000);
    const cur = read();
    samples.push({ cpu: ((cur.cpu - prev.cpu) / ((cur.at - prev.at) / 1000) / os.cpus().length) * 100, mem: cur.mem, gpu: null, enc: null });
    prev = cur;
  }
  return samples;
}

/* ---------- laele viewer comandado pelo DevTools ---------- */

async function cdpEval(expression) {
  let pages = null;
  for (let i = 0; i < 100 && !pages?.some((p) => p.type === 'page'); i++) {
    pages = await fetch(`http://127.0.0.1:${CDP}/json/list`).then((r) => r.json()).catch(() => null);
    await sleep(200);
  }
  const page = pages?.find((p) => p.type === 'page');
  if (!page) throw new Error('o laele viewer não abriu o DevTools');
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = () => j(new Error('DevTools recusou')))));
  const reply = new Promise((r) => (ws.onmessage = (e) => r(JSON.parse(e.data))));
  ws.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression, awaitPromise: true, returnByValue: true } }));
  const msg = await reply;
  ws.close();
  if (msg.result?.exceptionDetails) throw new Error(msg.result.exceptionDetails.exception?.description ?? 'erro na página');
  return msg.result?.result?.value;
}

// Relay de teste pede nome e senha; depois escolhe qualidade e o padrão e começa a transmitir.
const DRIVE = (res, fps) => `(async () => {
  const $ = (id) => document.getElementById(id);
  const wait = async (f, what) => { for (let i = 0; i < 300; i++) { const v = f(); if (v) return v; await new Promise((r) => setTimeout(r, 100)); } throw new Error('esperando ' + what); };
  await wait(() => !$('setup').hidden || !$('app').hidden, 'a tela inicial');
  if (!$('setup').hidden) {
    $('setup-submit').click();
    await wait(() => !$('name-field').hidden, 'o campo de nome');
    $('name').value = 'medir';
    $('password').value = 'medir';
    $('setup-submit').click();
  }
  await wait(() => !$('app').hidden, 'o app');
  document.querySelector('#res button[data-value="${res}"]').click();
  document.querySelector('#fps button[data-value="${fps}"]').click();
  (await wait(() => [...document.querySelectorAll('.source')].find((b) => b.title === 'laele medir'), 'o padrão na lista')).click();
  $('toggle').click();
  await wait(() => $('app').dataset.state === 'live' || $('app').dataset.state === 'error', 'ficar ao vivo');
  return $('status').textContent;
})()`;

/* ---------- roteiro ---------- */

app.whenReady().then(async () => {
  try {
    const relay = spawn('node', ['relay.js'], {
      cwd: path.join(BROADCASTER, '..', 'server'),
      env: { ...process.env, PORT: String(PORT), SENHA_TRANSMISSOR: 'medir', DISCORD_BOT_TOKEN: '', DISCORD_CLIENT_SECRET: '', STATIC_DIR: '' },
      stdio: 'ignore',
    });
    children.push(relay);

    const { bounds } = screen.getPrimaryDisplay();
    const pattern = new BrowserWindow({ ...bounds, frame: false, fullscreen: true, title: 'laele medir', webPreferences: { backgroundThrottling: false } });
    pattern.loadFile(path.join(__dirname, 'padrao.html'), { query: process.argv.includes('--mudo') ? { mudo: '1' } : {} });

    const viewer = new BrowserWindow({ show: false, webPreferences: { preload: path.join(__dirname, 'preload.js'), backgroundThrottling: false } });
    const result = new Promise((resolve, reject) =>
      ipcMain.on('medir', (_, what, data) => (what === 'fim' ? resolve(data) : what === 'erro' ? reject(new Error(data)) : null))
    );
    await sleep(1500); // relay e padrão de pé

    const userData = fs.mkdtempSync(path.join(os.tmpdir(), 'laele-medir-'));
    const exe = PUBLISHER ?? APP ?? process.execPath;
    const args = PUBLISHER
      ? ['--servidor', `${RELAY.replace('http', 'ws')}/ws/publish`, '--janela', 'laele medir', '--res', RES, '--fps', FPS]
      : [...(APP ? [] : [BROADCASTER]), `--remote-debugging-port=${CDP}`, `--user-data-dir=${userData}`];
    const broadcaster = spawn(exe, args, {
      env: { ...process.env, LAELE_SERVIDOR: RELAY },
      stdio: PUBLISHER ? ['ignore', 'ignore', 'inherit'] : 'ignore',
    });
    children.push(broadcaster);

    let status = 'publicador externo';
    for (let i = 0; PUBLISHER && i < 100; i++) {
      const { streams } = await fetch(`${RELAY}/streams`).then((r) => r.json());
      if (streams.length) break;
      if (i === 99 || broadcaster.exitCode !== null) throw new Error('o publicador não começou a transmitir');
      await sleep(200);
    }
    if (!PUBLISHER) status = await cdpEval(DRIVE(RES, FPS));
    console.log(`laele viewer: ${status}`);
    // Hora em que o app manda cada quadro de vídeo (só observa: embrulha o WebSocket.send da página).
    if (!PUBLISHER) await cdpEval(`(() => {
      window.__enviado = new Map();
      const send = WebSocket.prototype.send;
      WebSocket.prototype.send = function (d) {
        if (d instanceof Uint8Array && d[0] !== 2) __enviado.set(new DataView(d.buffer, d.byteOffset).getFloat64(1, true), Date.now());
        if (__enviado.size > 5000) __enviado.delete(__enviado.keys().next().value);
        return send.call(this, d);
      };
    })()`);
    viewer.loadFile(path.join(__dirname, 'espectador.html'), { query: { relay: RELAY, warmup: String(WARMUP), seconds: String(SECONDS), fps: FPS } });
    await sleep(WARMUP * 1000 + 1500);
    const samples = await (process.platform === 'win32' ? sampleWindows(broadcaster.pid, SECONDS) : sampleUnix(broadcaster.pid, SECONDS));
    const { frames, ...seen } = await result;
    // Publicador externo: o timestamp é a hora (µs desde 1970) em que o quadro chegou da captura.
    const sent = new Map(PUBLISHER ? frames.map(([ts]) => [ts, ts / 1000]) : await cdpEval('[...window.__enviado]'));
    const med = (a) => (a.sort((x, y) => x - y), a.length ? a[Math.floor(a.length / 2)] : null);
    const both = frames.filter(([ts]) => sent.has(ts));
    seen.etapasMs = {
      ateEnviar: med(both.map(([ts, drawn]) => sent.get(ts) - drawn)), // padrão desenhado -> app manda (captura, espera, codificador)
      rede: med(both.map(([ts, , got]) => got - sent.get(ts))), // app manda -> espectador recebe (WebSocket, relay)
      decodificar: med(frames.map(([, , got, out]) => out - got)),
    };

    const avg = (k) => (samples.length && samples[0][k] !== null ? +(samples.reduce((s, x) => s + x[k], 0) / samples.length).toFixed(1) : null);
    const max = (k) => (samples.length && samples[0][k] !== null ? +Math.max(...samples.map((x) => x[k])).toFixed(1) : null);
    let rev = '';
    try {
      rev = execFileSync('git', ['rev-parse', '--short', 'HEAD'], { cwd: BROADCASTER }).toString().trim();
    } catch {}
    const out = {
      quando: new Date().toISOString(),
      rotulo: LABEL,
      git: rev,
      sistema: `${process.platform} ${os.release()} ${process.arch}`,
      processador: os.cpus()[0]?.model.trim(),
      pedido: `${RES}p${FPS}`,
      status,
      cpuPct: { media: avg('cpu'), max: max('cpu') },
      memoriaMB: { media: avg('mem'), max: max('mem') },
      gpuPct: { media: avg('gpu'), max: max('gpu') },
      codificadorGpuPct: { media: avg('enc'), max: max('enc') },
      ...seen,
      // Quadros com imagem nova (quadro repetido não conta): o que faltou para FPS × segundos.
      quadrosPerdidos: Math.max(0, Math.round(Number(FPS) * SECONDS - seen.quadrosDistintos)),
    };
    console.log(JSON.stringify(out, null, 2));
    fs.appendFileSync(path.join(__dirname, 'resultados.jsonl'), JSON.stringify(out) + '\n');
    quit(0);
  } catch (e) {
    fail(e.stack ?? e.message);
  }
});

setTimeout(() => fail('passou do tempo limite'), (WARMUP + SECONDS + 120) * 1000).unref();
