# laele-captura-linux: como compilar, testar e medir

Contrato: `docs/modulo-nativo.md`. Escopo desta versão:

| Situação | O que o ajudante faz |
| --- | --- |
| X11 + Intel ou AMD com VA-API (driver `iHD`, `i965` ou Mesa `radeonsi`) | captura XShm, BGRX→NV12 e escala pela GPU (VPP), H.264 pelo VA-API |
| X11 + placa sem VPP (raro) | igual, mas a conversão vai pela CPU |
| X11 + NVIDIA (sem codificador H.264 no VA-API), máquina virtual, sem `libva` | `indisponivel` → WebCodecs |
| Wayland (`XDG_SESSION_TYPE=wayland` ou `WAYLAND_DISPLAY`) | `indisponivel` → WebCodecs |
| Tela X11 que não seja 24/32 bits BGRX, ou sem MIT-SHM | `indisponivel` → WebCodecs |

## Compilar

Só o Rust (nenhum pacote `-dev`: o x11rb fala o protocolo X pelo socket e o `libva` é aberto em tempo de execução).
No `ubuntu-latest` do GitHub não precisa instalar nada além do que já vem.

```sh
cd broadcaster/nativo
cargo test -p laele-captura-linux          # pedaços puros (conversão, escolha do monitor, codec do SPS)
cargo build --release -p laele-captura-linux
# custo da conversão pela CPU (o caminho de reserva):
cargo test --release -p laele-captura-linux -- --ignored --nocapture
```

No Windows dá para conferir que compila: `rustup target add x86_64-unknown-linux-gnu` e
`cargo check --target x86_64-unknown-linux-gnu -p laele-captura-linux` (não linka; só confere).

O binário compilado no `ubuntu-latest` (24.04) pede uma glibc recente (2.34 ou mais; a exata aparece em
`objdump -T laele-captura-linux | grep -o 'GLIBC_[0-9.]*' | sort -V | tail -1`). Num Linux mais antigo ele não abre e o
app fica no WebCodecs (ver "Riscos" no fim).

## Antes de testar: o PC tem o caminho?

```sh
echo $XDG_SESSION_TYPE              # tem de ser x11
vainfo | grep -E "Driver|H264.*EncSlice|VideoProc"
```

Precisa aparecer `VAProfileH264High` (ou `Main`/`ConstrainedBaseline`) com `VAEntrypointEncSlice` ou `EncSliceLP`.
`VAEntrypointVideoProc` é a conversão pela GPU (sem ela, vai pela CPU). Pacotes: Intel novo `intel-media-va-driver`
(Debian/Ubuntu; `intel-media-driver` no Arch), Intel antigo `i965-va-driver`, AMD `mesa-va-drivers` (no Fedora,
`mesa-va-drivers-freeworld`, porque o do Fedora vem sem H.264).

## Testar na mão

Guarde este decodificador como `ler.py` (separa eventos e pacotes e grava o H.264):

```python
import json, re, struct, sys
d = open(sys.argv[1], 'rb').read(); i = 0; n = [0, 0]; h = open('saida.h264', 'wb'); ultimo = -1
while i < len(d):
    t, = struct.unpack_from('<I', d, i); m = d[i + 4:i + 4 + t]; i += 4 + t
    ts, = struct.unpack_from('<d', m, 1)
    if m[0] == 255: print(json.loads(m[9:]))
    else:
        assert ts > ultimo, 'timestamp tem de crescer'; ultimo = ts
        if m[0] == 0: assert re.search(rb'\x00\x00\x01[\x07\x27\x47\x67]', m[9:80]), 'quadro-chave sem SPS'
        n[m[0]] += 1; h.write(m[9:])
print(f'{n[0]} quadros-chave, {n[1]} outros')
```

Tela inteira (com um monitor só, `screen:0:0` serve; com vários, o app manda o id do desktopCapturer, que é o átomo do
nome do monitor no RandR, e os `limites`):

```sh
B=./target/release/laele-captura-linux
( echo '{"cmd":"iniciar","fonte":{"id":"screen:0:0"},"res":1080,"fps":60,"bitrate":6000000}'
  sleep 5; echo '{"cmd":"chave"}'; sleep 1
  echo '{"cmd":"trocar","fonte":{"id":"screen:0:0"},"res":720,"fps":30,"bitrate":2500000}'
  sleep 3; echo '{"cmd":"parar"}' ) | $B > saida.bin
python3 ler.py saida.bin && ffprobe -v error -show_streams saida.h264 | grep -E "profile|width|height"
ffplay saida.h264
```

Esperado: `pronto` (com o codificador, ex. `VA-API renderD128 High (Intel iHD driver ...)`), `config` com
`avc1.64002A` (ou o perfil que o driver deu) e 1920x1080 60, pacotes, outro `config` 1280x720 30 depois do `trocar`, e
`fim`. Quadros-chave: o primeiro, um a cada 2 s, o do `chave` e o do `trocar`. Com a tela parada continuam saindo
quadros (pequenos) no ritmo do fps. O log (saída de erro) diz se a conversão foi pela GPU ou pela CPU.

Janela: pegue o XID com `xwininfo` (clique na janela; `Window id: 0x3a00007`) e mande em decimal:

```sh
X=$(xwininfo | awk '/Window id/{print strtonum($4)}')
( echo "{\"cmd\":\"iniciar\",\"fonte\":{\"id\":\"window:$X:0\"},\"res\":1080,\"fps\":30,\"bitrate\":4000000}"
  sleep 20; echo '{"cmd":"parar"}' ) | $B > saida.bin; python3 ler.py saida.bin
```

Durante os 20 s: cubra a janela com outra (tem de continuar aparecendo inteira), mude o tamanho (a imagem estica para o
tamanho do início, como o WebCodecs faz), minimize (repete o último quadro) e feche: tem de vir
`{"evento":"erro","mensagem":"a janela capturada foi fechada","fatal":false}` e os quadros continuam (repetidos).

Entrada fechada: `echo '{"cmd":"iniciar",...}' | $B > saida.bin` (sem `parar`) tem de terminar sozinho com `fim`.

Casos de `indisponivel` (tem de sair com código 0 e uma única mensagem):

```sh
echo | XDG_SESSION_TYPE=wayland $B | python3 ler.py /dev/stdin
echo | LIBVA_DRIVER_NAME=nada $B | python3 ler.py /dev/stdin      # simula PC sem VA-API
echo | DISPLAY= $B | python3 ler.py /dev/stdin
```

## Medir no app

Com o binário no lugar que o app procura (ver `docs/modulo-nativo.md`; no código, `resources/nativo/`), na pasta
`broadcaster`, 30 s cada, com e sem o nativo:

```sh
npx electron medir --res 1080 --fps 60 --rotulo linux-nativo
LAELE_SEM_NATIVO=1 npx electron medir --res 1080 --fps 60 --rotulo linux-webcodecs
node medir/resumo.js linux-nativo linux-webcodecs
```

Repita em cada máquina:

1. **X11 + Intel** (iGPU, driver `iHD`): o alvo é o da seção 11 do `docs/migracao-rust.md`: CPU bem menor, atraso
   igual ou menor, quadros perdidos iguais ou menos. Faça também com um monitor 1440p ou 4K (aí o VPP também reduz a
   escala; pela CPU isso seria caro, ver abaixo).
2. **X11 + AMD** (Mesa `radeonsi`): o mesmo. Confira no log se ficou na GPU ou caiu para a CPU.
3. **X11 + NVIDIA** (driver proprietário): o ajudante responde `indisponivel`, o log do app diz WebCodecs, e os números
   têm de ser iguais aos de `LAELE_SEM_NATIVO=1` (nada piorou).
4. **Wayland** (GNOME ou KDE): `indisponivel`, WebCodecs, números iguais aos de `LAELE_SEM_NATIVO=1`.

Também vale: um laptop híbrido Intel+NVIDIA (deve usar a Intel, `renderD128`) e assistir na atividade por alguns
minutos olhando cor (branco puro, vermelho) e texto pequeno.

## Custo esperado e o que foi medido

- Conversão pela CPU (reserva, medida num Ryzen 5 5600X, compilação genérica x86-64): 1080p→1080p 3,0 ms por quadro,
  1440p→1080p 10 ms, 1080p→720p 4,9 ms. A 60 fps com a tela mudando o tempo todo isso é 18% de um núcleo em 1080p e 60%
  com escala: por isso a conversão vai pela GPU sempre que o driver tem VPP. Com a tela parada não há conversão (a
  captura compara com a anterior e só repete o quadro).
- Pela GPU, a CPU só copia a imagem para a superfície (8 MB por quadro em 1080p, uns 0,5 a 1 ms); a escala e a cor saem
  de graça. Falta medir num PC de verdade.

## Riscos conhecidos (conferir nos testes acima)

- As structs do VA-API são escritas à mão (o libva é aberto em tempo de execução); os tamanhos e posições foram medidos
  com gcc sobre os cabeçalhos oficiais do libva e estão como `assert` em tempo de compilação no `va.rs`.
- O SPS/PPS e o cabeçalho de fatia vêm do driver (sem "packed headers"). Se o driver não escrever SPS/PPS no
  quadro-chave, o ajudante dá `erro` fatal antes do primeiro pacote e o app volta ao WebCodecs.
- No X11 com compositor, a captura da tela pega o que o servidor tem na raiz (como o ffmpeg `x11grab` e o Chromium);
  algum compositor exótico pode dar imagem preta: conferir no teste.
- glibc: compilado no Ubuntu 24.04, não abre em distribuições com glibc antiga (ex.: Ubuntu 20.04, Debian 11). Para
  cobrir mais PCs, compilar com `cargo zigbuild --target x86_64-unknown-linux-gnu.2.28` ou num contêiner antigo.
