# laele-captura: captura e H.264 nativos (contrato)

Opção A do `docs/migracao-rust.md` (seções 10 e 11), integrada como **executável ajudante** em vez de módulo napi-rs:
no Windows o napi-rs só compila com o MSVC (com a cadeia GNU ele exige um `libnode.dll` que o Electron não tem), e um
processo à parte já dá o isolamento que o módulo pediria (`utilityProcess`): se o nativo travar, só ele morre e o app
volta ao WebCodecs. Não depende da versão do Electron.

## Peças e donos

| Pasta | O quê | Quem mexe |
| --- | --- | --- |
| `broadcaster/nativo/comum` | comandos, saída, ritmo, SPS/PPS, `caber` (com testes) | ninguém sem combinar (é o contrato) |
| `broadcaster/nativo/windows` | duplicação do DXGI (telas) ou WGC (janelas) + D3D11 (BGRA→NV12) + Media Foundation (NVENC/QSV/AMF); base: `spike/captura-windows` | agente Windows |
| `broadcaster/nativo/macos` | ScreenCaptureKit + VideoToolbox | agente Mac |
| `broadcaster/nativo/linux` | PipeWire/portal ou X11 + VA-API/NVENC | agente Linux |
| `broadcaster/` (main.js, renderer.js, preload.js, package.json) e `.github/workflows/` | abrir o ajudante, repassar ao relay, voltar ao WebCodecs, empacotar | agente Electron |

Cada sistema gera o binário `laele-captura-<windows|macos|linux>` (`cargo build --release -p laele-captura-<sistema>`
em `broadcaster/nativo`). No instalador ele fica em `resources/nativo/` (electron-builder `extraResources`).

## Protocolo (entrada e saída padrão)

**Entrada:** uma linha JSON por comando (`comum::Comando`):

```json
{"cmd":"iniciar","fonte":{"id":"screen:0:0","display_id":"2528732444","limites":{"x":0,"y":0,"width":1920,"height":1080}},"res":1080,"fps":60,"bitrate":6000000}
{"cmd":"trocar","fonte":{"id":"window:132456:0"},"res":720,"fps":30,"bitrate":2500000}
{"cmd":"chave"}
{"cmd":"parar"}
```

- `fonte.id` é o id do `desktopCapturer` do Electron (a mesma lista de telas e janelas com miniaturas que o app já
  mostra). Janela: `window:<HWND no Windows | CGWindowID no Mac | XID no X11>:0`. Tela: `screen:<n>:0`, e o app manda
  junto o `display_id` e os `limites` da tela (`screen.getAllDisplays()`) para o ajudante achar o monitor.
- Opcionais (acesso remoto): `fonte.monitor` é o nome GDI da tela (`\\.\DISPLAY3`), que tem prioridade para achar o
  monitor, por exemplo a tela virtual que o `laele-remoto` acabou de criar; `cursor` (padrão `true`) liga ou desliga o
  ponteiro no vídeo (no modo de uso normal o ponteiro some do vídeo porque o navegador já desenha o dele).
- `res` 1080/720/480; o tamanho sai de `comum::caber` (igual ao `fitSize`). `bitrate` vem da tabela do app.
- Entrada fechada = `parar` (o ajudante nunca fica órfão).

**Saída:** `[u32 LE tamanho][mensagem]`, e a mensagem é **exatamente o formato do relay**
`[tipo u8][timestamp f64 LE µs][dados]`:

- tipo 0: quadro-chave H.264 Annex B, **com SPS/PPS** (`comum::SpsPps::completar`); tipo 1: quadro H.264;
- tipo 255: evento JSON (timestamp 0):
  - `{"evento":"pronto","versao","codificador"}`: logo ao abrir;
  - `{"evento":"config","codec":"avc1.64002A","largura","altura","fps"}`: depois de cada iniciar/trocar, antes do
    primeiro pacote. `fps` é o que vai de fato: se o codificador não aguenta 60, manda 30;
  - `{"evento":"erro","mensagem","fatal"}`: com `fatal: true` o ajudante sai em seguida;
  - `{"evento":"indisponivel","motivo"}`: este PC ou sistema não tem caminho nativo (sai com código 0);
  - `{"evento":"fim"}`: depois de `parar`.
- Timestamp: µs desde o `iniciar`, crescente (o app pode reescrever ao repassar).
- Nada além disso na saída padrão; log de depuração vai para a saída de erro (o app grava no log dele).

## Comportamento obrigatório (o mesmo do WebCodecs hoje)

- Ritmo: `comum::Ritmo`. Cada quadro novo vai direto para o codificador (`aceita_novo` → `codificando`); um relógio de
  `intervalo_ms` repete o último quadro quando a tela está parada (`precisa_repetir`); quadro-chave a cada 2 s, no
  primeiro quadro, depois de `trocar` e no comando `chave`.
- Atraso baixo: modo de baixa latência do codificador, sem quadros B, sem fila (codificador ocupado: o quadro fica de
  fora, como `encodeQueueSize > 2`). CBR no `bitrate`.
- H.264 que a atividade decodifica (`VideoDecoder`, Annex B, sem `description`): perfil High (`avc1.64002A`), senão
  Main (`avc1.4D402A`) ou Baseline (`avc1.42E02A`); o `codec` do evento diz qual.
- Troca de fonte/qualidade ao vivo e janela que muda de tamanho (reescala para caber, sem cair).
- Janela fechada ou fonte que sumiu: `erro` com `fatal: false` e continua repetindo o último quadro; o app decide.
- Windows, mouse de quem transmite: o WGC ligado troca o ponteiro de hardware por um desenhado na imagem, e em alguns
  jogos em tela cheia ele some para quem joga (desligar o cursor na captura não resolve). Por isso **telas** usam a
  duplicação do DXGI, com o ponteiro desenhado só no vídeo. O WGC fica para janelas, para o acesso remoto e de reserva
  (tela girada, tela em outra placa de vídeo, duplicação que não volta); o log diz qual está em uso. Compartilhando a
  **janela** do jogo o mouse ainda pode sumir: nesse caso, compartilhar a tela.
- Sem som: o som continua no app como hoje (Windows/Linux pelo `loopback-capture`; Mac sem som).
- Só H.264. Quando alguém pede VP8 (`evitar-h264`), o app usa o WebCodecs.

## Volta automática para o WebCodecs (agente Electron)

O app usa o WebCodecs quando: não há binário para o sistema; o ajudante responde `indisponivel`; sai, ou dá `erro`
fatal, ou não manda `config` em ~3 s; o relay pede `evitar-h264`. A volta acontece no meio da transmissão sem
derrubar quem assiste (manda `config` novo com o codec do WebCodecs e começa com quadro-chave). Uma opção no log diz
qual caminho está ativo. Variável de ambiente `LAELE_SEM_NATIVO=1` força o WebCodecs (para medir e comparar).

## Como testar

- `cargo test` em `broadcaster/nativo` (o `comum` tem testes; cada sistema acrescenta os seus).
- Na mão: `echo '{"cmd":"iniciar",...}' | laele-captura-<sistema>` e conferir os pacotes.
- No app: `npm start` com `testar-servidor.bat` / `ligar-servidor.bat`, e a medição repetível:
  `npx electron medir --res 1080 --fps 60` (com e sem `LAELE_SEM_NATIVO=1`). O alvo é o da seção 11 do
  `docs/migracao-rust.md`: CPU bem menor, atraso igual ou menor, quadros perdidos iguais ou menos.
- Regras de sempre: protocolo do relay sem mudança; todas as funções continuam; um commit por mudança, mensagens em
  português; sem tag nem release.

## laele-remoto-windows (acesso remoto)

Outro ajudante (`nativo/remoto`), aberto pelo `remoto.js` só enquanto o acesso remoto está ligado. Entrada e saída em
JSON por linha.

**Comandos:** `{"cmd":"tela","largura":1920,"altura":1080,"fps":60}` (cria a tela virtual no SudoVDA e a torna
principal), `{"cmd":"sem-tela"}` (remove e devolve a tela principal de antes), `{"cmd":"in","e":[...]}` (eventos do
site, abaixo) e `{"cmd":"parar"}`.

**Eventos:** `pronto {tela_virtual, controle}`, `tela {monitor, largura, altura, fps}`, `sem-tela {motivo}`,
`aviso {texto}`, e `indisponivel` fora do Windows.

**Entrada** (`activity/acesso.js`): `m` x,y de 0 a 1 (mouse absoluto), `r` x,y (relativo, modo jogos),
`b` b=0..4 d (botões), `w` x,y em 1/120 (roda), `k` c=`KeyboardEvent.code` d (teclado por scancode, ABNT2 incluso),
`g` i b lx ly rx ry lt rt (controle XInput pelo ViGEmBus), `g-` i (controle desconectado), `txt` s (texto do teclado do celular, até 64 caracteres, digitado como Unicode),
`solta` (solta tudo).
