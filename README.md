# laele viewer — transmissão de tela na atividade do Discord
```
[laele viewer] --WebSocket (H.264/VP8 + Opus) + conta--> [Vite :5173] --> [relay :8787] --> atividade no Discord
                                                            ^ túnel Cloudflare (único endereço público)
```

- `broadcaster/` — o **laele viewer**: app desktop para transmitir. Na primeira vez pede o endereço e a senha do servidor e a conta do Discord, e guarda tudo para as próximas vezes. Você escolhe a tela ou janela e a qualidade (1080p/720p/480p, 30/60 fps), e transmite com o som do PC, **menos o som do Discord** (evita eco). Dá para trocar a tela/janela e a qualidade durante a transmissão, sem desligar.
- `server/` — o **relay** e o **bot**: recebe o vídeo já codificado de cada laele viewer e repassa para quem está assistindo. Confere a conta do Discord, não deixa dois nomes iguais (nem a mesma conta transmitir duas vezes) e avisa no Discord quando alguém começa a transmitir.
- `activity/` — a página que roda dentro do Discord. Mostra quem está transmitindo, troca de tela, mostra duas lado a lado, tem volume por tela e tela cheia (botão ou duplo clique).
- `SENHA-TRANSMISSOR.txt` — a senha para transmitir (linha 2). Com o login do Discord ligado ela é opcional: se existir, vale junto com a conta do Discord. **Não vai para o GitHub.**

**Conta do Discord**: quem transmite entra com a conta do Discord. O nome na atividade é o apelido da pessoa no servidor, e o bot avisa na call em que ela está quando a transmissão começa. Ninguém consegue transmitir com o nome de outra pessoa.

**Nomes únicos**: duas pessoas não transmitem com o mesmo nome. "Zoë", "zoe" e "ZOE" contam como o mesmo. Quando alguém para de transmitir, o nome fica livre na hora.

**Atraso**: o vídeo vai por WebSocket, que funciona dentro do Discord. O Discord bloqueia WebRTC nas atividades, e o HLS ficava com segundos de atraso. Medido pelo proxy do Discord: ~30 ms do laele viewer até a atividade, mais a captura e a decodificação. Se a rede engasga, quadros atrasados são descartados em vez de acumular atraso.

**Não precisa abrir porta no roteador**: tudo passa pelo túnel.

## Instalar o laele viewer (quem vai transmitir)

| Sistema | Vídeo | Som do PC (sem o Discord) | Arquivo em **Releases** |
|---|---|---|---|
| Windows 10/11 | ✅ | ✅ | `laele-viewer-setup-<versão>.exe` |
| Linux (x64, PipeWire) | ✅ | ✅ | `laele-viewer-<versão>-linux-x64.AppImage` |
| Mac | ✅ | ❌ só vídeo | `…-mac-arm64.dmg` (chip Apple) ou `…-mac-x64.dmg` (Intel) |

1. Baixe o arquivo do seu sistema em **Releases** do repositório.
2. Instale. Não precisa de Node nem de mais nada.
   - **Windows**: abra o `.exe`, escolha a pasta de instalação (ou deixe a sugerida) e clique em **Instalar**. Ao terminar, o app abre sozinho. Ele cria um atalho na área de trabalho. Se aparecer "O Windows protegeu o computador" (o app não tem assinatura digital paga), clique em **Mais informações → Executar assim mesmo**.
   - **Mac**: abra o `.dmg` e arraste o app para Aplicativos. Na primeira vez, clique com o botão direito no app → **Abrir** (o app não tem assinatura da Apple). Depois libere em Ajustes do Sistema → Privacidade e Segurança → **Gravação de Tela** e abra o app de novo.
   - **Linux**: `chmod +x laele-viewer-*.AppImage` e abra. Se não abrir, instale `libfuse2`. No Wayland, quem escolhe a tela é o seletor do sistema. Sem codificador H.264, o app usa VP8, que pesa mais no processador em 1080p60.
3. Na primeira vez, com o Discord aberto no PC (o app, não o site, e não como administrador), coloque o endereço e a senha que o dono do servidor passou, clique em **Entrar com o Discord** e em **Autorizar** na janela que o Discord mostra. Fica tudo salvo: nas próximas vezes o app abre direto. Seu nome passa a ser o seu apelido no servidor do bot.
4. Entre numa call do servidor, escolha a tela ou janela e a qualidade e clique em **Transmitir** (um bipe avisa quando liga e quando desliga). O bot manda o link da atividade no chat da call em que você está. Dá para trocar tela e qualidade com a transmissão no ar. No canto superior direito aparece a call atual; clique ali para escolher "Não avisar no Discord".

Para trocar de servidor ou senha, use **Alterar servidor ou senha**. Para trocar de conta, use **Desvincular conta** e entre de novo.

**Atualizar**: o ícone ⓘ ao lado do nome, na barra do app, mostra a versão instalada e procura uma mais nova nas Releases (um ponto aceso no ícone avisa que tem). No Windows, **Atualizar** baixa a versão nova e mostra só uma janelinha "Atualizando o laele viewer…" (sem a tela do instalador), na mesma pasta; no fim o app abre de novo sozinho. No Mac e no Linux, o download abre no navegador.

### Log (para entender erros em outros computadores)

O app grava tudo o que acontece num arquivo: versão e sistema, cada tentativa de transmitir, qualidade e codec escolhidos, captura de som, quedas de conexão e erros. Senhas não vão para o log. Peça para a pessoa clicar em **Abrir logs** no app e te mandar o `laele-viewer.log`:

- Windows: `%APPDATA%\laele viewer\logs`
- Mac: `~/Library/Logs/laele viewer`
- Linux: `~/.config/laele viewer/logs`

Quando passa de 1 MB, o arquivo atual vira `laele-viewer.old.log` e começa um novo.

### Gerar os instaladores

Ao enviar uma tag de versão, o GitHub Actions gera os instaladores dos três sistemas e anexa à Release (`.github/workflows/instaladores.yml`):

```powershell
git tag v1.2.0; git push origin v1.2.0
```
**Endereço do servidor**: não vai no instalador nem no repositório. Cada pessoa digita no app o endereço que o dono do servidor passar, e ele fica salvo no PC dela.

Para gerar só o do seu sistema: `cd broadcaster; npm i; npm run dist` (sai em `broadcaster/dist/`). Para rodar sem instalar: `npm start`.

## Servidor (um PC fica ligado para todos)

### 1. Instalar uma vez

1. **Node.js** 20 ou mais novo.
2. **cloudflared**: `winget install Cloudflare.cloudflared`
3. Dependências:
   ```powershell
   cd server; npm i; cd ..\activity; npm i
   ```
4. Só para o relay de teste, sem bot do Discord: crie `SENHA-TRANSMISSOR.txt` e escreva a senha na linha 2. Com o login do Discord (passo 3) a senha não é usada.

### 2. Criar a atividade no Discord

1. https://discord.com/developers/applications → **New Application** → dê um nome (é o que aparece na lista de atividades).
2. Em **General Information**, copie o **Application ID** e crie `activity/.env` (veja `activity/.env.example`):
   ```
   VITE_DISCORD_CLIENT_ID=seu_id_aqui
   ```
   Reinicie o `npm start` da atividade depois de criar o arquivo.
3. **Activities → Settings**: ative **Enable Activities** e, em **Supported Platforms**, marque **Web**, **iOS** e **Android** além de Desktop (sem isso a atividade não aparece no celular).
4. **Activities → URL Mappings**: em `/` (Root Mapping), coloque o endereço público do servidor **sem** `https://`.
5. **App Testers**: adicione seus amigos pelo nome de usuário. Eles precisam aceitar o convite (chega por e-mail ou DM). Enquanto o app não é verificado, só você e os testers conseguem abrir a atividade: é isso que a mantém privada.
6. **Installation**: em *Installation Contexts* deixe **Guild Install**, copie o *Install Link*, abra-o e adicione o app ao seu servidor.

### 3. Bot que avisa quando alguém transmite

O bot manda no chat da call em que a pessoa está algo como "🔴 **Ethan** começou a transmitir. Clique para assistir", com um link que abre a atividade naquela call. Quando a transmissão acaba, a mensagem muda para "parou de transmitir". O Discord não deixa bots abrirem a atividade sozinhos, por isso o link.

1. No portal, em **Bot**, clique em **Reset Token** e copie o token. **Não mande para ninguém**: quem tem o token controla o bot.
2. Copie `server/.env.example` para `server/.env` e cole o token depois de `DISCORD_BOT_TOKEN=`.
3. Adicione o bot a cada servidor onde ele vai avisar, abrindo este link (permissões: ver canais, mandar mensagens, inserir links, criar convite):
   `https://discord.com/oauth2/authorize?client_id=SEU_CLIENT_ID&scope=bot&permissions=19457` (troque `SEU_CLIENT_ID` pelo *Application ID* do portal)
4. **Login com o Discord** (nome e call de quem transmite): no portal, em **OAuth2**, clique em **Reset Secret** e copie o *Client Secret* para `server/.env`, numa linha `DISCORD_CLIENT_SECRET=`. **Não mande para ninguém.** Na mesma página, em **Redirects**, adicione os endereços de volta do login e salve:
   - o endereço público do servidor seguido de `/auth/callback`;
   - `http://localhost:5173/auth/callback` (para quem transmite do próprio PC do servidor).
5. Reinicie o relay (`cd server; npm start`). O terminal deve mostrar "Bot conectado como …".

O bot só avisa em calls onde tem permissão para mandar mensagem e criar convite. Sem `DISCORD_CLIENT_SECRET`, o login fica desligado: o laele viewer pede o nome digitado e o bot não avisa.

### 4. Rodar (cada um num terminal, a partir desta pasta)

```powershell
cd server; npm start
```
```powershell
cd activity; npm start
```
```powershell
cloudflared tunnel --url http://localhost:5173
```
O cloudflared mostra o endereço público. **Ele muda toda vez que o túnel reinicia.** Quando isso acontecer, atualize o URL Mapping no portal e passe o endereço novo para quem transmite: por isso vale usar um endereço fixo.

Para conferir o relay: `cd server; npm test`.

### Alternativa: um processo só (Pterodactyl ou outro host)

`node pterodactyl.js` faz tudo sozinho. Ele instala as dependências, compila a atividade e sobe o relay já servindo a página. Também baixa o `cloudflared` (no Linux) e abre o túnel. A porta vem de `SERVER_PORT`, que o Pterodactyl define, ou de `PORT`. O jeito normal, com três terminais, continua funcionando igual.

No Pterodactyl:

1. Crie um servidor com o egg **Node.js** e escolha a imagem do Node 22 ou mais novo.
2. Suba os arquivos do repositório para o servidor, ou use a opção de Git do egg (repositório privado pede um token do GitHub).
3. Arquivo de inicialização (*Main file* / *JS file*): `pterodactyl.js`.
4. Senha, token e ID: use as variáveis do painel, se o egg deixar criá-las. Se não deixar, use os arquivos:
   - `SENHA_TRANSMISSOR` ou o arquivo `SENHA-TRANSMISSOR.txt`
   - `DISCORD_BOT_TOKEN` e `DISCORD_CLIENT_SECRET` em `server/.env`
   - `VITE_DISCORD_CLIENT_ID` em `server/.env` ou `activity/.env`
   - `CLOUDFLARE_TUNNEL_TOKEN` (opcional, veja abaixo) em `server/.env`
5. Ligue o servidor. O console mostra o endereço público. Coloque esse host no URL Mapping do portal e passe o endereço para quem transmite.

**Sem Cloudflare (recomendado num servidor próprio):** a Cloudflare pode bloquear o domínio por passar vídeo ao vivo pelo plano grátis. Num servidor com IP próprio, deixe o nginx do servidor na frente:

1. Aponte um subdomínio (registro A) para o IP do servidor. Se o DNS estiver na Cloudflare, deixe a nuvem **cinza** (só DNS).
2. No Pterodactyl, crie a alocação no IP `127.0.0.1` (a porta não fica aberta na internet, só o nginx acessa) e coloque `TUNEL=nao` nas variáveis ou em `server/.env`. O nginx chega ao servidor pela rede do Docker: coloque também `PROXY_CONFIAVEL` com o IP do Docker no host (geralmente `172.18.0.1`; `ip addr show pterodactyl0` mostra). Sem isso o relay não confia no IP que o nginx informa e todo mundo parece vir do mesmo IP.
3. Copie [docs/nginx.conf](docs/nginx.conf) para o servidor, troque o domínio e a porta e rode `certbot --nginx -d <seu subdomínio>`.
4. No portal do Discord: URL Mapping `/` = o subdomínio e redirect = `https://` + o subdomínio + `/auth/callback`. Quem transmite coloca `https://` + o subdomínio no app.

O relay manda uma cópia do vídeo para cada pessoa que assiste: 5 pessoas numa live de ~4 Mbps pedem ~20 Mbps de upload do servidor.

**Só com o painel (sem acesso à máquina):** não dá para pôr nginx na frente, então o próprio relay fala HTTPS na porta da alocação. O Discord aceita porta no URL Mapping.

1. No painel, anote o IP público (ou o nome do node) e a porta da alocação e aponte o subdomínio para ele (registro A para IP, CNAME para nome).
2. Tire o certificado no seu PC com o acme.sh por registro TXT (`renovar-certificado.bat` faz a renovação) e envie `fullchain.cer` e a chave (`….key`) para a pasta `server/` pelo gerenciador de arquivos do painel.
3. Variáveis (painel ou `server/.env`): `TUNEL=nao`, `TLS_CERT=fullchain.cer`, `TLS_KEY=<seu subdomínio>.key` (caminhos a partir de `server/`).
4. No portal do Discord: URL Mapping `/` = subdomínio`:`porta e redirect = `https://` + subdomínio`:`porta + `/auth/callback`. Quem transmite coloca o mesmo endereço com `https://` no app.

O certificado vale 90 dias: renove no PC, reenvie os dois arquivos e reinicie o servidor. Confira se a hospedagem permite streaming de vídeo (uma cópia por pessoa assistindo).

Sem `CLOUDFLARE_TUNNEL_TOKEN` (e sem `TUNEL=nao`), o endereço muda a cada reinício. Para um **endereço fixo** pela Cloudflare:

1. Pegue um domínio. Um grátis serve: o [DigitalPlat FreeDomain](https://dash.domain.digitalplat.org) Um domínio pago `.xyz` custa poucos reais por ano.
2. Adicione o domínio na Cloudflare (plano grátis) e troque os nameservers dele para os que a Cloudflare indicar.
3. Na Cloudflare, vá em **Zero Trust → Networks → Tunnels → Create a tunnel → Cloudflared** e copie o token que aparece no comando.
4. Em **Public Hostname** do túnel, crie um subdomínio → `HTTP` → `localhost:<porta do servidor>`.
5. Coloque o token em `CLOUDFLARE_TUNNEL_TOKEN`, reinicie o servidor e use esse subdomínio no URL Mapping e no app. Ele não muda mais.

## Assistir

Entre num canal de voz do servidor → ícone de atividades (🚀) → escolha o app. Ou clique no link que o bot mandou.

- A barra de baixo lista quem está transmitindo. Clique num nome para mostrá-lo na tela selecionada (a de borda mais clara).
- O botão à direita alterna entre uma e duas telas.
- Passe o mouse sobre uma tela para ver o som e a tela cheia. O som só começa depois do primeiro clique (regra de autoplay); cada tela lembra o volume da última vez. Esc sai da tela cheia.

**Quem vê o quê**: quem transmite numa call de um servidor com o bot aparece só para quem abre a atividade naquele servidor. O relay pergunta ao Discord, com o token do bot, onde cada atividade foi aberta. Fora de call, ou numa call de grupo/DM, o laele viewer mostra um **código de sala** e quem assiste digita o código no campo da barra. O endereço aberto no navegador não mostra nada. Limite: alguém na call pode copiar o número da sessão da atividade para uma pessoa de fora.

Teste sem Discord: rode um relay sem `DISCORD_BOT_TOKEN` (relay de teste); aí tudo aparece para todos em http://localhost:5173.

## Acesso remoto (usar o PC de outro lugar)

Use o seu PC de qualquer navegador, fora de casa, sem instalar nada no outro computador.

1. No laele viewer, clique no ícone de monitor ao lado do **Sobre**. O app mostra uma **senha de 9 números**.
2. No outro computador, abra `https://<seu domínio>/acesso` e digite a senha. O botão de copiar link já leva a senha junto.
3. Escolha o modo:
   - **Jogos:** 60 fps, mais bitrate e o mouse preso na tela (movimento cru, como num jogo). Controles de Xbox e PlayStation ligados no navegador viram um controle de Xbox no PC. Esc solta o mouse.
   - **Uso normal:** 30 fps, imagem mais nítida para texto, o mouse é o seu de sempre e a tela segue o tamanho da janela do navegador.

**No celular ou tablet** (deitado fica melhor):
- **Uso normal:** a tela vira um touchpad. Arraste para mover o mouse, toque para clicar, toque com dois dedos para o botão direito, arraste com dois dedos para rolar, e toque duas vezes e arraste para arrastar. O botão de teclado abre o teclado do celular, com uma fileira de Esc, Tab, Ctrl, Alt, Shift, Win e setas.
- **Jogos:** aparece um controle de Xbox na tela (analógicos, direcional, ABXY, gatilhos). O botão de controle na barra esconde ele; aí a tela vira touchpad. Um controle de verdade ligado no celular também funciona.

Detalhes:
- **Código fixo:** com a chave ligada, o código fica o mesmo sempre que o acesso remoto liga, mesmo depois de reiniciar o PC. **Novo código** troca ele (e o novo vira o fixo).
- Só uma pessoa por vez. **Novo código** derruba quem está conectado; **Desligar acesso remoto** encerra tudo. Errar a senha 10 vezes bloqueia o IP por um tempo.
- Ligar o acesso remoto para a transmissão para o Discord, se houver uma.
- **Windows:** na primeira vez, o app oferece instalar dois drivers (pede administrador):
  - **Tela virtual** (SudoVDA): cria uma tela do tamanho de quem conecta. Sem ele, quem conecta vê o monitor principal.
  - **Controle** (ViGEmBus): necessário para usar controles.
- Mouse, teclado e controle só funcionam no Windows por enquanto. No Linux e no Mac dá para ver a tela, mas não controlar.
- O Windows não deixa controlar a tela de senha nem as janelas de administrador (UAC). Desbloqueie o PC antes de sair.
- Quem tem a senha controla o PC. Não passe a senha para ninguém e gere um código novo se ela vazar.

## Levar o servidor para outro computador

Clone o repositório no outro PC, instale Node.js e cloudflared e siga a seção "Servidor". Copie também `server/.env` e `activity/.env` (e `SENHA-TRANSMISSOR.txt`, se usar o relay de teste), que não vão para o GitHub. Se o endereço mudar, atualize o URL Mapping no portal e passe o endereço novo para quem transmite.

## Problemas comuns

- **"Não consegui falar com o servidor"**: o relay não está rodando, ou o endereço digitado no app não é o do servidor (**Alterar servidor ou senha**).
- **"Sua conta já está transmitindo em outro lugar"**: cada conta do Discord abre uma transmissão por vez.
- **"Muitas tentativas de transmitir seguidas"**: o relay aceita 30 tentativas por IP a cada 10 minutos. Espere ou reinicie o relay.
- **"Senha errada"** / **"Muitas senhas erradas seguidas"** : confira `SENHA-TRANSMISSOR.txt` (e reinicie o relay se ela foi trocada). Depois de 5 erros seguidos o relay bloqueia aquele IP por 10 minutos.
- **"Este aparelho não consegue mostrar vídeo …"**: o navegador de quem assiste não decodifica o codec escolhido pelo laele viewer.
- **Eco do Discord mesmo assim**: a exclusão vale para o app desktop do Discord. Discord aberto no navegador não é excluído.
- **Seletor diz "Bot do Discord fora do ar"**: falta o token em `server/.env`, o token está errado (veja o terminal do relay) ou o bot não foi adicionado a nenhum servidor.
- **Atividade em branco no Discord**: URL Mapping desatualizado ou Activities desativado.
- **Endereço fixo**: use um túnel nomeado do Cloudflare (precisa de domínio) ou o domínio estático grátis do ngrok, e adicione o host em `allowedHosts` no `activity/vite.config.js`.
