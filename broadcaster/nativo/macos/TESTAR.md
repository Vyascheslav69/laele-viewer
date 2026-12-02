# Testar o laele-captura-macos num Mac

Nada disto foi rodado num Mac ainda: o código só passou no `cargo check` (alvos `aarch64-apple-darwin` e
`x86_64-apple-darwin`) e nos testes de unidade no Windows. Contrato: `docs/modulo-nativo.md`.

## 1. Compilar

Precisa do Xcode ou das Command Line Tools (`xcode-select --install`) e do Rust (`rustup`).

```sh
cd broadcaster/nativo
cargo test -p laele-captura-macos            # AVCC -> Annex B
cargo build --release -p laele-captura-macos # target/release/laele-captura-macos
```

O build já sai com assinatura ad-hoc do linker (Apple Silicon exige). Para o outro processador:
`rustup target add x86_64-apple-darwin && cargo build --release --target x86_64-apple-darwin -p laele-captura-macos`.

## 2. Permissão de Gravação de Tela

O macOS dá a permissão ao app que abre o ajudante, não ao binário. Na mão, quem abre é o Terminal (ou iTerm):
Ajustes do Sistema → Privacidade e Segurança → Gravação de Tela → ligar o Terminal e reabrir o Terminal.
Sem isso o ajudante responde `indisponivel` ("sem permissão de Gravação de Tela") e sai: é o esperado.

## 3. Mandar um `iniciar` na mão

Salve isto como `ler.js` (fora do repositório). Ele lê a saída do ajudante, mostra os eventos, conta os pacotes e
grava o H.264 em `saida.h264`:

```js
const fs = require('fs'); const out = fs.createWriteStream('saida.h264');
let buf = Buffer.alloc(0), chaves = 0, quadros = 0, ultimo = -1;
process.stdin.on('data', (d) => {
  buf = Buffer.concat([buf, d]);
  while (buf.length >= 4 && buf.length >= 4 + buf.readUInt32LE(0)) {
    const m = buf.subarray(4, 4 + buf.readUInt32LE(0)); buf = buf.subarray(4 + m.length);
    const tipo = m[0], ts = m.readDoubleLE(1), dados = m.subarray(9);
    if (tipo === 255) { console.log('evento', dados.toString()); continue; }
    if (ts <= ultimo) console.log('TIMESTAMP NÃO CRESCEU', ts); ultimo = ts;
    tipo === 0 ? chaves++ : quadros++; out.write(dados);
    if (tipo === 0) console.log(`chave em ${(ts / 1e6).toFixed(2)} s, SPS/PPS: ${dados[4] & 0x1f}=7? ${(dados[4] & 0x1f) === 7}`);
  }
});
setInterval(() => console.log(`chaves ${chaves}, quadros ${quadros}`), 2000);
```

O id da tela é o CGDirectDisplayID (`screen:<id>:0`, o mesmo do `desktopCapturer`); o de uma janela,
`window:<CGWindowID>:0`. Os dois aparecem no app (`desktopCapturer.getSources` no DevTools do laele viewer).

```sh
B=target/release/laele-captura-macos
( echo '{"cmd":"iniciar","fonte":{"id":"screen:1:0","display_id":"1"},"res":1080,"fps":60,"bitrate":6000000}'
  sleep 5; echo '{"cmd":"chave"}'
  sleep 5; echo '{"cmd":"trocar","fonte":{"id":"window:<id>:0"},"res":720,"fps":30,"bitrate":2500000}'
  sleep 10; echo '{"cmd":"parar"}' ) | $B | node ler.js
ffplay saida.h264   # ou: ffmpeg -i saida.h264 -c copy saida.mp4 e abrir no QuickTime
```

(`1` é o id da tela principal na maioria dos Macs com uma tela só; se der "a tela não existe mais", ache o id.)

## 4. O que conferir

- [ ] Abre com `pronto` dizendo `VideoToolbox H.264 (hardware, baixa latência)` (ou sem "baixa latência", e o
      log de erro diz por quê).
- [ ] `config` com `avc1.64002A` (High) e tamanho de `caber`: tela Retina 2880x1800 em 1080 → 1728x1080.
- [ ] Primeiro pacote é chave, com SPS/PPS (o `ler.js` mostra `7? true`); chave a cada ~2 s e logo depois de `chave`.
- [ ] Tela parada: os quadros continuam chegando (~60/s ou ~30/s), repetidos pelo relógio.
- [ ] `trocar` para uma janela: `config` novo, chave logo em seguida, a imagem é a janela (com o cursor).
- [ ] Mudar o tamanho da janela: em até 1 s sai `config` com o tamanho novo e a imagem não fica cortada nem
      esticada. **Conferir que a imagem volta mesmo com a janela parada depois de redimensionar** (risco: o
      ScreenCaptureKit pode não mandar quadro novo até algo mudar).
- [ ] Fechar a janela: `erro` com `fatal: false`, e os quadros continuam (último quadro repetido).
- [ ] `parar` (ou fechar a entrada, Ctrl+C no `echo`): `fim` e sai com código 0.
- [ ] Sem permissão (desligue o Terminal em Gravação de Tela): `indisponivel` e sai com código 0.
- [ ] `saida.h264` toca liso no `ffplay`, cores certas (não lavadas nem escuras demais).
- [ ] CPU no Monitor de Atividade: o ajudante deve ficar bem abaixo do Electron com WebCodecs.

## 5. Medir no app

Depende do agente Electron já abrir o ajudante (`resources/nativo/laele-captura-macos`). Com isso, na pasta
`broadcaster`, com o relay de teste rodando:

```sh
npx electron medir --res 1080 --fps 60 --segundos 30 --mudo --rotulo mac-nativo
LAELE_SEM_NATIVO=1 npx electron medir --res 1080 --fps 60 --segundos 30 --mudo --rotulo mac-webcodecs
```

O app precisa da permissão de Gravação de Tela (o Electron em desenvolvimento, ou o laele viewer instalado).
Alvo (seção 11 do `docs/migracao-rust.md`): CPU bem menor, atraso igual ou menor, quadros perdidos iguais ou menos.
Compare também 720p30 e uma janela.

## Riscos conhecidos

- **Permissão:** o macOS atribui a Gravação de Tela ao "processo responsável" (o app que abriu o ajudante). Se o
  ajudante empacotado for visto como app à parte, o macOS pode pedir a permissão para ele ou negar: aí sai
  `indisponivel` e o app fica no WebCodecs.
- **Assinatura:** o binário sai com assinatura ad-hoc. Dentro do instalador ele precisa ser assinado (e
  notarizado) junto com o app; com ad-hoc, o Gatekeeper ou a permissão podem recusar.
- **macOS 12.0 a 12.2:** sem ScreenCaptureKit. O `build.rs` liga o ScreenCaptureKit com link fraco para o
  binário abrir e responder `indisponivel`; se o link fraco não pegar, o dyld mata o processo antes do `main` e o
  app volta ao WebCodecs do mesmo jeito (sai sem `config`).
