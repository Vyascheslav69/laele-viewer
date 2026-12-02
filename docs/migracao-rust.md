# Migração do laele viewer para Rust: lista de tarefas

Documento de passagem para a sessão que vai reescrever o **laele viewer** (`broadcaster/`, hoje Electron) em Rust.
O relay (`server/`) e a atividade do Discord (`activity/`) **não mudam**: o app novo precisa falar exatamente o mesmo
protocolo. Tudo o que está aqui foi tirado do código atual (versão 1.7.0) e de problemas reais que já apareceram.

## 1. Contexto e motivo

- O laele viewer captura uma tela ou janela do PC, codifica o vídeo (H.264, ou VP8 quando alguém não decodifica
  H.264) e o som do PC **sem o som do Discord**, e manda para o relay por WebSocket. O relay repassa para quem
  assiste na atividade do Discord.
- Motivo da migração: o Electron pesa (cerca de 300 MB de memória transmitindo, instalador de 109 a 119 MB).
- **Já medido** (seção 9, ferramenta em `broadcaster/medir`). O suspeito antigo não se confirmou: o `goLive` só passa
  pelo canvas quando o tamanho do quadro não bate; no caso normal o `VideoFrame` reaproveita a imagem da placa de
  vídeo, sem cópia. O que pesava era o **atraso**: 106 ms em 1080p30, quase todo na captura do Chromium. Dois ajustes
  baratos no Electron (seção 9) levaram para 26 ms. A comparação das opções em Rust com esses números está na seção 10.

## 2. Decisões que ainda estão em aberto (perguntar ao dono antes de começar)

> Atualização: a seção 10 compara as opções com números medidos e traz uma recomendação. Os requisitos do dono hoje são:
> Windows, Mac e Linux funcionando em todas as etapas, e o caminho atual (WebCodecs no Electron) como alternativa
> automática onde o nativo não existir ou falhar. Isso praticamente descarta trocar o Electron pelo Tauri (seção 10).

1. **Tauri ou Rust nativo puro?**
   - **Tauri com a captura no navegador interno (WebView2):** o mais barato (cerca de 4 a 6 dias), porque reaproveita
     a interface e o `renderer.js`. **Limitação confirmada:** o WebView2 não deixa o app escolher qual tela ou janela
     capturar. O `getDisplayMedia` sempre abre a janela de escolha do próprio navegador (o evento `ScreenCaptureStarting`
     só permite ou bloqueia). Perde-se a lista própria de telas e janelas com miniaturas. O dono desistiu dessa
     opção por enquanto por causa disso.
   - **Tauri com captura e codificação nativas em Rust** (interface em HTML, todo o trabalho pesado em Rust): mantém
     a lista própria, é o mais leve. Estimativa: 10 a 17 dias de trabalho mais rodadas de teste em PCs diferentes.
   - **Rust nativo com interface nativa** (Slint, egui, iced): mesmo trabalho da opção anterior, mais refazer a
     interface e o tema.
2. **Mac e Linux:** a sugestão é começar **só pelo Windows** e manter o Electron para Mac e Linux até a versão Rust
   deles ficar pronta. As duas versões falam com o mesmo relay e podem conviver.

## 3. Protocolo com o relay (não pode mudar)

Fonte: `server/relay.js` e `broadcaster/renderer.js`.

- **Conexão:** WebSocket em `<servidor>/ws/publish`, com `http` trocado por `ws` (`https` vira `wss`).
- **Endereço do servidor:** vem embutido no app (`broadcaster/servidor.json`, gravado pelo GitHub Actions a partir do
  segredo `LAELE_SERVIDOR`; a variável de ambiente `LAELE_SERVIDOR` ao abrir o app sobrescreve, para testes). Sem os
  dois, `http://localhost:8787`. A pessoa não digita endereço nem senha desde a 1.7.0.
- **Primeira mensagem (texto JSON):** com login do Discord no servidor, só `{ "session": "<sessão>" }` (o relay ignora o
  `"password"` que versões antigas ainda mandam). Relay de teste, sem login do Discord: `{ "name": "<nome>", "password": "<senha>" }`
  (a senha só fica na memória enquanto o app está aberto).
- **Resposta:** `{ "type": "ok" }` ou `{ "type": "error", "code": "<código>" }`. Códigos e o que mostrar:
  - `senha`: senha errada (só relay de teste), volta para a configuração;
  - `bloqueado`: 5 senhas erradas seguidas (só relay de teste), o IP fica 10 minutos bloqueado;
  - `limite`: muitas tentativas de transmitir seguidas do mesmo IP (30 em 10 min): "espere alguns minutos";
  - `conta`: esta conta do Discord já está transmitindo em outro lugar;
  - `nome`: já tem alguém transmitindo com esse nome;
  - `sessao`: a sessão não vale, apaga e pede para vincular de novo;
  - `discord`: a conta não está em nenhum servidor do bot (ou o bot está fora do ar);
  - `nome-vazio`.
  - Sem resposta em 8 s: "não achei o servidor".
- **Depois do `ok`, mande a configuração (texto):**
  `{ "type": "config", "video": { "codec": "avc1.64002A" | "avc1.4D402A" | "avc1.42E02A" | "vp8" }, "audio": { "codec": "opus", "sampleRate": 48000, "numberOfChannels": 2, "bitrate": 128000 } }`.
  Sem som (Mac hoje), omita `audio`. Mande de novo sempre que trocar de tela, qualidade ou codec: quem assiste
  recria o decodificador e espera o próximo quadro-chave.
- **Quadros (binário):** `[tipo u8][timestamp float64 little-endian, em microssegundos][dados]`.
  - tipo `0`: vídeo quadro-chave; `1`: vídeo delta; `2`: áudio Opus.
  - **H.264 em Annex B** (com códigos de início `00 00 00 01`), não AVCC.
  - **Todo quadro-chave precisa trazer SPS e PPS.** Alguns codificadores por hardware só mandam no primeiro, e quem
    entra depois fica para sempre em "esperando a primeira imagem". O relay hoje completa os que vierem sem
    (`completeKeyframe`), mas o app novo deve mandar certo.
  - O timestamp de vídeo e o de áudio usam o mesmo relógio (desde o início da transmissão).
- **Mensagens que o relay manda para o app (texto JSON):**
  - `{ "type": "viewers", "count": N }`: quantas pessoas estão assistindo. Mostrar "Ninguém assistindo ainda",
    "1 pessoa assistindo" ou "N pessoas assistindo".
  - `{ "type": "evitar-h264" }`: alguém não decodifica H.264 (o Discord de algumas pessoas não tem H.264 nem por
    software). **Trocar para VP8 ao vivo**, sem parar, até o fim desta transmissão, e mostrar no status "Em VP8:
    alguém não consegue ver o formato normal." Na próxima transmissão, volta a tentar H.264.
- **Outras rotas HTTP do relay usadas pelo app:**
  - `GET /auth/config` → `{ "discord": bool, "clientId": "<id da aplicação>" }`. Relay antigo sem a rota: tratar como sem login.
  - `POST /auth/discord` com `{ "code": "<código>" }` → `{ "session": "<sessão>" }`.
  - `GET /me` com o cabeçalho `X-Session: <sessão>` → `{ "name": "<apelido>" }`.
    Respostas: 403 sessão inválida, 404 fora dos servidores do bot, 502 erro ao perguntar ao Discord.

## 4. Lista de funcionalidades a reproduzir

Marque cada item. Entre parênteses, onde está no código atual.

### Configuração e conta
- [ ] Primeira vez: só o botão **Entrar com o Discord**. Relay de teste sem login do Discord: nome e senha
      (`renderer.js`, `showSetup`).
- [ ] **Login pelo Discord aberto no PC** via RPC local (`main.js`, `discordAuthorize`):
  - Windows: pipe `\\?\pipe\discord-ipc-0` até `-9`. Mac: `$TMPDIR/discord-ipc-N`. Linux: `$XDG_RUNTIME_DIR`, mais
    `app/com.discordapp.Discord` (Flatpak) e `snap.discord`.
  - Mensagem: `[op int32 LE][tamanho int32 LE][JSON]`. op 0 = handshake `{ "v": 1, "client_id": "<id>" }`, 1 =
    comando, 2 = fechou.
  - No `READY`, mande `{ "cmd": "AUTHORIZE", "args": { "client_id": "<id>", "scopes": ["identify"] }, "nonce": "<aleatório>" }`.
    A resposta traz `data.code`, que vai para `POST /auth/discord`.
  - Erros a tratar: acesso negado (`EPERM`/`EACCES`) = Discord aberto como administrador; nenhum pipe = Discord
    fechado; `access_denied` = a pessoa recusou; tempo limite de 2 minutos.
- [ ] Mostrar o apelido (`GET /me`) e conferir a cada 5 s com a janela em primeiro plano. Sessão inválida: apagar e
      pedir para vincular de novo.
- [ ] "Desvincular conta" (relay de teste: "Trocar nome ou senha").
- [ ] **Código de sala:** fora de call, o `ok` traz `room`; mostrar o código (clicar copia) para quem assiste digitar.
- [ ] **Dados salvos hoje** (no `localStorage` do Electron): `name`, `session`, `res`, `fps` (`server` e `password`
      de versões antigas são apagados ao abrir).
      Decidir se o app novo importa esses dados ou se a pessoa digita de novo uma vez. Eles ficam no LevelDB do
      Electron em `%APPDATA%\laele viewer\Local Storage\leveldb`.

### Escolher o que transmitir
- [ ] Lista de **telas e janelas com miniaturas** (`main.js`, seção "lista de telas e janelas"). Detalhes que
      deram trabalho e precisam continuar:
  - Listar só janelas que aparecem na barra de tarefas: visíveis, com título, sem dono, que não sejam
    "ferramenta" (`WS_EX_TOOLWINDOW`) e não ocultas pelo DWM (cloaked).
  - **Janelas minimizadas** também aparecem. Ao escolher uma, restaurar sem roubar o foco: alguns apps, como o
    Discord, ignoram `ShowWindowAsync` de outro processo e só obedecem `WM_SYSCOMMAND SC_RESTORE`.
  - Listar sem travar a interface (hoje existe um contorno porque o `desktopCapturer` travava 0,5 s).
- [ ] **Trocar de tela ou janela ao vivo**, sem derrubar a conexão: só manda a `config` nova e um quadro-chave.

### Qualidade e codificação
- [ ] Resolução 1080p, 720p ou 480p: limita a largura a 1920, 1280 ou 854 e a altura a 1080, 720 ou 480, mantém a
      proporção, **nunca aumenta** e usa dimensões pares (`fitSize`).
- [ ] 30 ou 60 fps. Se o PC não aguenta 60, cai para 30 e mostra "Este PC não aguenta 60 fps, então ficou em 30."
- [ ] Taxa de bits: 1080p 4 Mbps, 720p 2,5 Mbps, 480p 1,2 Mbps; × 1,5 em 60 fps (`BITRATE`).
- [ ] Ordem de codec: H.264 High 4.2 (`avc1.64002A`), Main 4.2 (`avc1.4D402A`), Baseline (`avc1.42E02A`) e, se
      nenhum servir, VP8. Modo de baixa latência.
- [ ] Quadro-chave a cada 2 s (pelo relógio), para quem entra no meio esperar no máximo isso.
- [ ] **Atraso baixo** (medido, seção 9): no Windows a captura é pedida a 120 quadros/s mesmo transmitindo a 30/60 (o
      Chromium entrega com ~2 batidas do relógio dele de atraso), e cada quadro novo vai direto para o codificador, com
      folga de meio quadro e média de `fps` por segundo; com a tela parada, um relógio repete o último quadro.
- [ ] **Trocar a qualidade ao vivo**, sem parar.
- [ ] **VP8 nativo** obrigatório (pelo pedido `evitar-h264`). Em Rust, isso significa compilar a libvpx junto.
- [ ] **Controle de congestionamento:** se a fila do WebSocket passar de 1,5 MB, descartar vídeo até o próximo
      quadro-chave e pedir um quadro-chave forçado (o áudio continua). Não acumular atraso.
- [ ] Se o codificador estiver atrasado, pular o quadro em vez de enfileirar.

### Áudio do PC sem o Discord
- [ ] Reaproveitar a biblioteca Rust **`loopback-capture`** (MIT, <https://github.com/WerdoxDev/loopback-capture>),
      que já é o que o app usa hoje por baixo (é um addon Node em Rust). Ela tem a feature `node-addon`; sem ela, dá
      para usar direto como crate. Windows: WASAPI, com exclusão de árvore de processos a partir do build 20348.
      Linux: PipeWire.
- [ ] Excluir a **árvore de processos do Discord**: achar o PID raiz entre os processos `Discord*.exe` (desktop,
      PTB e Canary). Sem Discord aberto, excluir o próprio laele viewer, para manter o mesmo modo de captura.
- [ ] Vigiar: se o Discord abrir ou reiniciar durante a transmissão, reiniciar a captura excluindo o PID novo.
- [ ] Formato: PCM 16 bits, estéreo, 48 kHz. Codificar em **Opus 128 kbps**.
- [ ] **Relógio do áudio:** a captura não entrega trechos silenciosos e chega em rajadas. Codificar exatamente o
      tempo que passou desde o início: som real da fila e silêncio onde faltar. Guardar no máximo 200 ms na fila;
      se passar disso, descartar o mais antigo (`pumpAudio`).
- [ ] Mac hoje vai sem som.

### Janela e sistema
- [ ] Barra de título própria no tema, com minimizar e fechar. **Fechar esconde na bandeja** e a transmissão
      continua.
- [ ] **Bandeja do sistema** com "Abrir laele viewer", "Abrir logs" e "Fechar" (que sai de verdade).
- [ ] **Uma instância só:** abrir de novo traz a janela escondida.
- [ ] Bipe ao começar (grave para agudo) e ao parar (agudo para grave).
- [ ] Status: "Pronto para transmitir", "Conectando…", "Ao vivo em 1080p 60 fps.", erros em rosa, contagem de
      quem assiste.
- [ ] **Logs** num arquivo (`log.js`): versão, sistema, cada tentativa de transmitir, codec e qualidade escolhidos,
      captura de som, quedas e erros. **Nunca gravar a senha.** Gira quando passa de 1 MB (`laele-viewer.old.log`).
      Botão "Abrir logs". Pasta no Windows: `%APPDATA%\laele viewer\logs`.
- [ ] Ícone ⓘ na barra: versão instalada e busca de atualização, com um ponto aceso quando tem versão nova.
- [ ] Tema visual: copiar `broadcaster/style.css` (cores `--plum` #12081f, `--violet` #8b5cf6, `--orchid` #c084fc,
      `--lilac` #ede4ff, `--haze` #9a8bb8; fontes Unbounded e Figtree).

## 5. Instalador e atualização (Windows)

O que existe hoje e deve continuar (`broadcaster/build/instalador.nsh`):

- [ ] **Instalador numa tela só, no tema:** logo, "laele viewer", subtítulo, campo da pasta com "Alterar…" e botão
      roxo "Instalar". Depois o progresso no mesmo tema e, no fim, abre o app sozinho. Sempre instala numa
      subpasta `laele viewer` (sem barra dupla quando a pasta é a raiz de um disco).
- [ ] **Atualização como a do Discord:** com `--updated`, pula a tela da pasta e mostra só uma janelinha (320×340,
      sem barra de título): logo, "Atualizando o laele viewer…", barra em pílula e "O app abre de novo sozinho".
      Instala na mesma pasta e reabre o app **pelo executável** (na atualização os atalhos não são recriados).
- [ ] **Compatibilidade com quem ainda está no Electron:** o laele viewer em Electron (1.5.x) atualiza assim:
      pega na última Release do GitHub o **primeiro arquivo que termina em `.exe`**, baixa e roda com
      `/S --updated --force-run`. Para o Electron virar Rust sozinho na próxima atualização:
  - publique **um único `.exe`** por Release para Windows;
  - esse instalador precisa aceitar `/S --updated --force-run`;
  - ele precisa **remover a instalação do Electron**: registro `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall`,
    appId `com.laele.viewer`, desinstalador `Uninstall laele viewer.exe` na pasta antiga;
  - de preferência, reaproveitar a pasta antiga.
- [ ] Se usar o Tauri: o instalador NSIS e o plugin de atualização dele exigem uma chave de assinatura das
      atualizações e um `latest.json` na Release. Personalizar o NSIS do Tauri para ter a tela única e a janelinha.
- [ ] Ajustar `.github/workflows/instaladores.yml`: hoje gera os três sistemas com o electron-builder e anexa
      `dist/*.exe`, `*.dmg` e `*.AppImage` à Release da tag `v*`. A versão vem do `package.json` e precisa bater
      com a tag; senão o app oferece a mesma "atualização" para sempre.

## 6. Pegadinhas que já aconteceram

- **Discord sem H.264:** em alguns PCs (Discord 1.0.9270, Chrome 152, Windows) a atividade recusa H.264 em
  qualquer configuração, inclusive por software. Por isso o VP8 e o pedido `evitar-h264`. A atividade manda ao log
  do relay qual placa de vídeo o Discord daquela pessoa usa.
- **SPS/PPS só no primeiro quadro-chave** com codificador por hardware: veja a seção 3.
- **Discord aberto como administrador** bloqueia o pipe do RPC (`EPERM`). Mostrar uma mensagem clara.
- **Instalação silenciosa com caixa de mensagem escondida:** uma vez o `/S` travou com uma caixa que ninguém via.
  Por isso a atualização mostra janela.
- Linux: no Wayland quem escolhe a tela é o seletor do sistema (portal). Sem codificador H.264, usar VP8.

## 7. Como testar (critérios de aceite)

- [ ] Transmitir e assistir pela atividade, com duas pessoas entrando **depois** do início (testa SPS/PPS e quadro-chave).
- [ ] Um espectador que recusa H.264: o app troca para VP8 ao vivo e a pessoa passa a ver.
- [ ] Trocar tela e qualidade ao vivo, sem queda.
- [ ] Som do PC chega e o som do Discord não (sem eco). Abrir o Discord no meio da transmissão.
- [ ] Rede engasgando: o atraso não acumula.
- [ ] Testar em placas NVIDIA, AMD e Intel. Só há uma RTX 3060 no PC do dono; erros de codec costumam aparecer só
      em outras máquinas.
- [ ] Atualizar a partir do Electron 1.5.x para a versão Rust, e da Rust para a Rust seguinte.
- [ ] Comparar com o Electron na mesma máquina usando `broadcaster/medir` (seção 9): processador, GPU, memória,
      atraso e quadros perdidos em 1080p30 e 1080p60. A opção `--app <executável>` mede um app instalado.
- [ ] Rodar os testes do relay (`cd server; npm test`): o protocolo não pode mudar.

## 8. Ordem sugerida

1. Medir o Electron atual: processador e memória transmitindo 1080p60.
2. Decidir as questões da seção 2 com o dono.
3. Esqueleto: janela, tema, dados salvos, logs, bandeja, uma instância.
4. Login pelo Discord (RPC) e as rotas do relay.
5. WebSocket, protocolo, contagem de quem assiste.
6. Áudio (`loopback-capture` + Opus).
7. Lista de telas e janelas, captura, codificação H.264 por hardware.
8. VP8 e a troca ao vivo por `evitar-h264`.
9. Instalador, atualização e migração a partir do Electron.
10. Testes da seção 7 em PCs de amigos.

## 9. Medições (dezembro de 2026)

**Ferramenta:** `broadcaster/medir`. Na pasta `broadcaster`: `npx electron medir --res 1080 --fps 60 --segundos 30 --rotulo x`
(ou `medir\rodar.ps1 <rótulo>` para 1080p30 e 1080p60, duas vezes cada; `node medir/resumo.js` mostra a tabela). Ela:

- sobe um relay local de teste (porta 8790, sem bot) e abre um **padrão de teste** em tela cheia na tela principal:
  movimento constante, um tom contínuo (a captura de som e o Opus trabalham) e, na faixa de cima, o relógio
  (`Date.now`) em código de barras;
- abre o laele viewer com os dados numa pasta temporária (não toca na conta vinculada de verdade) e o comanda pelo
  DevTools (`--remote-debugging-port`): escolhe a qualidade e o padrão e clica em Transmitir. **O app não muda nada
  para ser medido**, então dá para medir qualquer versão, inclusive instalada (`--app <executável>`);
- assiste como a atividade (`/ws/watch`, `VideoDecoder` com `optimizeForLatency`) e lê o relógio em cada quadro
  decodificado: **atraso = agora − relógio desenhado** (do padrão desenhado até sair do decodificador; não inclui o
  último quadro de tela de quem assiste, ~8 a 16 ms, igual para todas as versões). Também separa as etapas: até o app
  mandar, rede/relay e decodificação;
- amostra a árvore de processos do app: CPU como no Gerenciador de Tarefas (% da máquina toda), memória privada e GPU
  por mecanismo (3D/cópia/codificador) nos contadores do Windows. Mac/Linux: CPU e memória (RSS) pelo `ps`, sem GPU
  (não há contador por processo). **Quadros perdidos** = quadros sem imagem nova em relação a `fps × segundos`;
- `--mudo` tira o som do padrão (separa o custo do som).

**Máquina:** Windows 11 (26200), Ryzen 5 5600X, RTX 3060, tela principal 1920×1080 a 60 Hz. H.264 High
(`avc1.64002A`) por hardware em todas. Média de duas rodadas de 30 s.

| Versão | Pedido | CPU (máx) | GPU | Codificador da GPU | Memória | Atraso p50 / p95 | Quadros novos/s | Perdidos em 30 s |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| antes (1.7.0) | 1080p30 | 7,8% (11,8) | 13% | 6% | 293 MB | 106 / 121 ms | 29,3 | 22 |
| depois | 1080p30 | 8,8% (12,8) | 15% | 5,6% | 298 MB | 26 / 32 ms | 29,9 | 3 |
| antes (1.7.0) | 1080p60 | 11,5% (18,8) | 16% | 10,4% | 297 MB | 64 / 74 ms | 57,3 | 82 |
| depois | 1080p60 | 11,3% (14,6) | 15% | 9,6% | 296 MB | 26 / 31 ms | 57,6 | 74 |

Em 60 fps a tela de 60 Hz entrega uns 57 quadros novos por segundo à captura; o app antigo completava com quadros
repetidos (62,5/s no total), o novo não repete.

**Onde estava o atraso** (1080p30, antes): até o app mandar 104 ms, rede e relay 1 ms, decodificar 0 ms. Num
experimento isolado, capturar uma janela de outro programa (`window:<hwnd>:0`, o caminho nativo do Windows) levava
~90 ms até a hora de codificar, contra ~32 ms pelo caminho interno do Chromium; o codificador em si leva ~6 ms. O
atraso da captura cai com a taxa pedida (30 → 90 ms, 60 → 48 ms, 120 → 24 ms): o Chromium busca o quadro num relógio
próprio. Tela inteira se comporta igual. Desligar o capturador WGC (`WebRtcAllowWgcWindowCapturer` /
`WebRtcAllowWgcScreenCapturer`) não mudou nada.

**O que mudou** (um commit cada):

1. Captura pedida a 120 quadros/s no Windows (o envio continua em 30/60): 106 → 36 ms em 30 fps, 64 → 39 ms em 60 fps,
   +1,6 ponto de CPU em 30 fps. Mac e Linux seguem pedindo a taxa do envio até alguém medir lá.
2. Cada quadro novo vai direto para o codificador (antes esperava o próximo tique do relógio): 36 → 26 ms e
   39 → 26 ms, CPU igual ou menor (sem quadros repetidos). Quadro-chave a cada 2 s pelo relógio. Testado: troca de tela
   e de qualidade ao vivo, janela parada (o relógio repete a ~15/s), 30 ↔ 60 fps ao vivo, som contínuo e quem entra no
   meio (primeira imagem em 1,7 a 1,9 s).

**Onde está o custo que sobrou** (1080p30, % de um núcleo): processo principal ~27 (captura do Chromium e repasse do
som), processo da GPU ~27 (cópias e o codificador), página ~38 (`VideoFrame`, Opus, fila do som). O som inteiro custa
~1 ponto da máquina (padrão mudo: 8,5% contra 9,4%). Memória: principal 81 MB, GPU 101 MB, página 76 MB; é o piso do
Electron, quase nada é da transmissão.

**Relay:** com uma transmissão sintética de 6 Mbps, o processo do relay usa 0,6% de um núcleo com 1 espectador, 2,8%
com 10 e 7,5% com 50. Não pesa; o limite ali é a banda de upload de quem hospeda.

**Instaladores (v1.7.0, sem mudança):** Windows 109 MB, Mac arm64 112 MB, Mac x64 119 MB, Linux 119 MB.

**Não medido:** Mac e Linux (sem máquina aqui) e placas AMD/Intel.

## 10. Rust: opções comparadas e recomendação

Com os números da seção 9, o que um caminho nativo ainda pode ganhar no Windows é **CPU** (de ~9–11% para uns 3–4%:
a captura e a codificação sairiam do Chromium, como no OBS com WGC + NVENC) e **uns 5 a 10 ms de atraso** (captura
por evento, sem o relógio do Chromium). A memória quase não muda enquanto o Electron continuar (o piso dele é
~260 MB), e o instalador cresce uns poucos MB.

| Opção | Ganha | Custa | Risco | Atende "3 sistemas + alternativa automática"? |
| --- | --- | --- | --- | --- |
| **A. Módulo nativo (napi-rs) no Electron**, por sistema: Windows WGC + Media Foundation (NVENC/QSV/AMF por trás) e o WASAPI que já existe; Mac ScreenCaptureKit + VideoToolbox; Linux PipeWire/portal + VA-API/NVENC | CPU −5 a −7 pontos, atraso −5 a −10 ms | Windows 1,5–2,5 semanas; Mac 1–1,5; Linux 2–3 (VA-API varia muito por placa). Prebuilds por sistema no GitHub Actions | Médio: bugs de driver só aparecem em outras placas (SPS/PPS, limite de sessões do NVENC). Código nativo travando derruba o processo: rodar num `utilityProcess` à parte e cair no WebCodecs se ele morrer | **Sim**: um sistema por vez, e o WebCodecs continua onde o nativo não existe ou falha |
| **B. Tauri com captura e codificação nativas** | Memória −150 a −200 MB, instalador de ~110 para ~10–15 MB, mais o ganho de A | Todo o A **mais** reescrever o processo principal (bandeja, uma instância, atualização, instalador NSIS no tema, RPC do Discord, logs): 4–6 semanas | Alto | **Não**: no Mac (WKWebView) e no Linux (WebKitGTK) não há `getDisplayMedia` com a fonte escolhida pelo app nem WebCodecs completo; se o nativo falhar lá, não sobra alternativa |
| **C. Partes do relay em Rust** | Quase nada (0,6% de um núcleo por transmissão) | 1 semana | Baixo | Não se aplica: não se paga |

**Recomendação:** opção **A, começando pelo Windows**, e só depois de um **teste curto (1 a 2 dias)**: um executável
Rust à parte que captura com WGC e codifica com Media Foundation, medido com a mesma ferramenta (`--app`), para
confirmar o ganho de CPU antes de integrar. Se o teste der menos de ~3 pontos de CPU de ganho, não vale o risco e o
Electron com os ajustes da seção 9 fica como está. B fica de fora enquanto o requisito da alternativa automática valer
no Mac e no Linux; C não se paga.

## 11. Resultado do teste em Rust (dezembro de 2026)

**O quê:** `spike/captura-windows`, um executável Rust à parte (não entra no app): captura com WGC
(`Windows.Graphics.Capture`) ou com a duplicação de tela do DXGI, converte BGRA → NV12 na GPU (processador de vídeo
do D3D11) e codifica no codificador de hardware pelo Media Foundation (aqui "NVIDIA H.264 Encoder MFT"), com o mesmo
ritmo do `renderer.js` e o protocolo atual. Só vídeo. Medido com `npx electron medir --publicador
../spike/captura-windows/target/release/captura-windows.exe` (compila com `cargo build --release`; a cadeia GNU do
Rust basta).

**Como foi medido:** Electron (código atual) e Rust intercalados na mesma sessão, 2 rodadas de 30 s de cada, mesma
máquina da seção 9. A CPU agora vem do tempo de processador acumulado (o contador antigo era inteiro por processo e
arredondava; os números de CPU da seção 9 são do método antigo, mais altos). A tela da máquina mudou entre as duas
medições (a placa informa 300 Hz e há um monitor virtual a 60 Hz): o atraso do Electron foi de 26 para 52 ms sem
mudar o código, então só vale comparar linhas da mesma tabela.

| Pedido | Versão | CPU | GPU | Memória | Atraso p50 / p95 | Quadros novos/s | Perdidos em 30 s |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1080p30 | Electron | 4,6% | 6% | 265 MB | 52 / 56 ms | 29,1 | 27 |
| 1080p30 | Rust | 0,2% | 6% | 29 MB | 38 / 40 ms | 30,0 | 0 |
| 1080p60 | Electron | 6,2% | 11% | 284 MB | 52 / 56 ms | 56,6 | 102 |
| 1080p60 | Rust | 0,2% | 12% | 29 MB | 39 / 40 ms | 59,9 | 2 |

O laele viewer aberto e parado (sem transmitir, sem foco) usa ~0% de CPU e 210 MB.

**Onde vai o tempo no Rust:** o quadro chega da captura ~35 ms depois de desenhado (WGC de janela, WGC de tela e
duplicação de tela dão o mesmo), o codificador leva 2,5 ms e rede + decodificar ~3 ms. O que sobra é o caminho do
próprio Windows (o padrão desenha, a página apresenta, o DWM compõe), que nenhuma captura evita.

**Conclusão:** o critério do teste (pelo menos ~3 pontos de CPU a menos) passou: a transmissão sai de 4,6–6,2% para
0,2% (mais o som, ~1 ponto, que continuaria no Electron), com menos atraso (−13 ms) e quase nenhum quadro perdido.
Estimativa da opção A no Windows: CPU ~1–1,5% no total, memória ~240 MB (o Electron parado + o módulo).

**Cuidados aprendidos:**
- A duplicação de tela do DXGI segura a trava do device enquanto espera o próximo quadro: precisa de um device próprio
  e texturas compartilhadas (keyed mutex), senão trava o codificador.
- O NVENC pelo Media Foundation manda SPS/PPS no quadro-chave; o teste completa assim mesmo os que vierem sem.
- Falta no teste e precisa no módulo de verdade: relógio que repete o último quadro com a tela parada, troca de
  tela/qualidade ao vivo, janela que muda de tamanho, som, queda para o WebCodecs se o nativo falhar, e testar em placas
  AMD e Intel (AMF e QSV pelo mesmo Media Foundation).

## 12. App com o ajudante nativo (laele-captura, dezembro de 2026)

Integrado como executável ajudante por sistema (`docs/modulo-nativo.md`). Medido no app inteiro (vídeo pelo ajudante,
som pelo app como antes), intercalado com o WebCodecs forçado (`LAELE_SEM_NATIVO=1`), 2 rodadas de 30 s, mesma máquina
e mesma tela da seção 11:

| Pedido | Vídeo | CPU | GPU | Memória | Atraso p50 / p95 | Quadros novos/s | Perdidos em 30 s |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1080p30 | WebCodecs | 4,7% | 6% | 264 MB | 36–52 / 39–57 ms | 29,2 | 24–25 |
| 1080p30 | nativo | 1,6% | 6% | 213 MB | 39 / 40–41 ms | 30,0 | 0 |
| 1080p60 | WebCodecs | 6,4% | 11% | 279 MB | 52 / 56 ms | 55,7 | 120–139 |
| 1080p60 | nativo | 1,8% | 12% | 228 MB | 39 / 40–41 ms | 60,0 | 0–1 |

Teste funcional (relay local, quatro espectadores): troca de tela ao vivo (inclusive para janela parada), 720p e
30 → 60 fps ao vivo, som contínuo, quem entra no meio vê a primeira imagem em 0,9 a 1,8 s, e matar o ajudante no meio
volta ao WebCodecs em menos de 1 s sem derrubar ninguém. Mac e Linux: compilam (`cargo check`), mas não rodaram numa
máquina de verdade; roteiros em `broadcaster/nativo/macos/TESTAR.md` e `broadcaster/nativo/linux/TESTAR.md`.
