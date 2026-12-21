// laele-remoto-windows: o lado do PC no acesso remoto. Cria a tela virtual (driver SudoVDA) do tamanho de quem
// controla, aplica mouse e teclado (SendInput) e liga controles de Xbox virtuais (driver ViGEmBus).
// Conversa com o app pela entrada e saída padrão: comandos em JSON, um por linha (protocolo.rs); eventos em JSON,
// um por linha:
//   { "evento": "pronto", "tela_virtual": bool, "controle": bool }   ao abrir: quais drivers estão instalados
//   { "evento": "tela", "monitor": "\\\\.\\DISPLAY5", "largura", "altura" }   tela virtual pronta (é a principal)
//   { "evento": "sem-tela", "motivo": "…" }   sem tela virtual: a captura fica na tela principal de sempre
//   { "evento": "aviso", "mensagem": "…" }    algo não funcionou, mas segue (ex.: sem driver de controle)
// Entrada fechada (o app morreu) = parar: solta teclas, desliga os controles e tira a tela virtual.
mod protocolo;
#[cfg(windows)]
mod win;

use std::io::Write;

pub fn evento(v: serde_json::Value) {
    let mut out = std::io::stdout().lock();
    if writeln!(out, "{v}").and_then(|_| out.flush()).is_err() {
        std::process::exit(0);
    }
}

#[cfg(windows)]
fn main() {
    win::rodar();
}

#[cfg(not(windows))]
fn main() {
    evento(serde_json::json!({ "evento": "indisponivel", "motivo": "o acesso remoto com tela virtual e controle é só no Windows" }));
}
