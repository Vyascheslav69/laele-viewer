// laele-captura para linux (contrato: docs/modulo-nativo.md). Primeira versão: X11 + VA-API (Intel/AMD).
// Wayland, NVIDIA e qualquer PC sem esse caminho respondem "indisponivel" e o app fica no WebCodecs.
mod puro;
#[cfg(target_os = "linux")]
mod sessao;
#[cfg(target_os = "linux")]
mod va;
#[cfg(target_os = "linux")]
mod x11;

#[cfg(target_os = "linux")]
fn main() {
    sessao::rodar();
}

#[cfg(not(target_os = "linux"))]
fn main() {
    laele_comum::indisponivel("este executável é só para linux");
}
