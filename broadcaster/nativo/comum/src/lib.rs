// Parte comum do laele-captura (igual nos três sistemas): comandos que chegam do app pela entrada padrão,
// pacotes e eventos que saem pela saída padrão, ritmo de envio igual ao renderer.js e ajudas de H.264.
// Contrato completo: docs/modulo-nativo.md. Mudar algo aqui muda o contrato: combine antes.
use serde::Deserialize;
use std::io::{BufRead, Write};
use std::sync::mpsc;

/* ---------- comandos (entrada padrão, uma linha JSON por comando) ---------- */

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Limites {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Fonte escolhida no app, como o desktopCapturer do Electron a descreve.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Fonte {
    /// "screen:<n>:0" ou "window:<id>:0" (no Windows o id da janela é o HWND; no Mac, o CGWindowID).
    pub id: String,
    /// Telas: display_id do desktopCapturer e limites da tela (screen.getAllDisplays) para achar o monitor.
    #[serde(default)]
    pub display_id: Option<String>,
    #[serde(default)]
    pub limites: Option<Limites>,
    /// Acesso remoto: nome do monitor no Windows ("\\\\.\\DISPLAY5"), o da tela virtual. Vale mais que os limites.
    #[serde(default)]
    pub monitor: Option<String>,
}

impl Fonte {
    pub fn e_janela(&self) -> bool {
        self.id.starts_with("window:")
    }
    /// O número do meio do id ("window:132456:0" -> 132456).
    pub fn numero(&self) -> Option<u64> {
        self.id.split(':').nth(1)?.parse().ok()
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Opcoes {
    pub fonte: Fonte,
    /// Altura pedida: 1080, 720 ou 480 (a largura sai de `caber`).
    pub res: u32,
    /// 30 ou 60. Se o codificador não aguentar 60, use 30 e diga no evento "config".
    pub fps: u32,
    /// Bits por segundo (o app manda a mesma tabela do WebCodecs).
    pub bitrate: u32,
    /// Desenhar o cursor do mouse na imagem (padrão: sim). O acesso remoto no modo normal manda false: quem controla
    /// já vê o próprio cursor, sem o atraso da imagem.
    #[serde(default = "sim")]
    pub cursor: bool,
}

fn sim() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(tag = "cmd", rename_all = "lowercase")]
pub enum Comando {
    /// Começa a capturar e codificar.
    Iniciar(Opcoes),
    /// Troca fonte e/ou qualidade ao vivo: manda "config" de novo e recomeça com quadro-chave.
    Trocar(Opcoes),
    /// Quadro-chave já (alguém entrou e precisa).
    Chave,
    /// Para tudo, manda "fim" e sai.
    Parar,
}

/// Lê os comandos numa thread. Entrada fechada (o app morreu) vira `Parar`, para o ajudante nunca ficar órfão.
pub fn comandos() -> mpsc::Receiver<Comando> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for linha in std::io::stdin().lock().lines() {
            let Ok(linha) = linha else { break };
            if linha.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Comando>(&linha) {
                Ok(c) => {
                    if tx.send(c).is_err() {
                        return;
                    }
                }
                Err(e) => erro(&format!("comando inválido: {e}"), false),
            }
        }
        let _ = tx.send(Comando::Parar);
    });
    rx
}

/* ---------- saída padrão: [u32 LE tamanho][mensagem] ---------- */
// mensagem = [tipo u8][timestamp f64 LE µs][dados], o mesmo formato que o relay recebe:
//   tipo 0 = quadro-chave H.264, 1 = quadro H.264 (Annex B), 255 = evento (dados = JSON UTF-8, timestamp 0).

pub const EVENTO: u8 = 255;

fn escrever(tipo: u8, ts_us: f64, partes: &[&[u8]]) {
    let total: usize = 9 + partes.iter().map(|p| p.len()).sum::<usize>();
    let mut out = std::io::stdout().lock();
    let r = out
        .write_all(&(total as u32).to_le_bytes())
        .and_then(|_| out.write_all(&[tipo]))
        .and_then(|_| out.write_all(&ts_us.to_le_bytes()))
        .and_then(|_| partes.iter().try_for_each(|p| out.write_all(p)))
        .and_then(|_| out.flush());
    if r.is_err() {
        std::process::exit(0); // o app fechou a saída: não há para quem mandar
    }
}

/// Um quadro codificado. Quadro-chave tem de trazer SPS/PPS (use `SpsPps::completar`).
pub fn pacote(chave: bool, ts_us: f64, dados: &[u8]) {
    escrever(if chave { 0 } else { 1 }, ts_us, &[dados]);
}

pub fn evento(json: serde_json::Value) {
    escrever(EVENTO, 0.0, &[json.to_string().as_bytes()]);
}

/// Primeiro evento, logo ao abrir: versão e o codificador escolhido (vai para o log do app).
pub fn pronto(codificador: &str) {
    evento(serde_json::json!({ "evento": "pronto", "versao": env!("CARGO_PKG_VERSION"), "codificador": codificador }));
}

/// Depois de cada iniciar/trocar, antes do primeiro pacote.
pub fn config(codec: &str, largura: u32, altura: u32, fps: u32) {
    evento(serde_json::json!({ "evento": "config", "codec": codec, "largura": largura, "altura": altura, "fps": fps }));
}

/// `fatal`: o ajudante vai sair e o app deve voltar ao WebCodecs.
pub fn erro(mensagem: &str, fatal: bool) {
    evento(serde_json::json!({ "evento": "erro", "mensagem": mensagem, "fatal": fatal }));
}

pub fn fim() {
    evento(serde_json::json!({ "evento": "fim" }));
}

/// Para sistemas (ou PCs) sem caminho nativo: avisa e sai com código 0. O app fica no WebCodecs.
pub fn indisponivel(motivo: &str) -> ! {
    evento(serde_json::json!({ "evento": "indisponivel", "motivo": motivo }));
    std::process::exit(0);
}

/* ---------- ritmo (igual ao goLive do renderer.js) ---------- */

/// Cada quadro novo vai direto para o codificador, com folga de meio quadro e média de `fps` por segundo;
/// com a tela parada repete o último; quadro-chave a cada 2 s pelo relógio ou quando pedido.
pub struct Ritmo {
    intervalo: f64,
    devido: f64,
    ultima_chave: f64,
    forcar: bool,
}

impl Ritmo {
    pub fn new(fps: u32) -> Self {
        Ritmo { intervalo: 1000.0 / fps as f64, devido: 0.0, ultima_chave: f64::NEG_INFINITY, forcar: true }
    }
    pub fn intervalo_ms(&self) -> f64 {
        self.intervalo
    }
    /// Chegou um quadro novo da captura: codificar agora?
    pub fn aceita_novo(&self, agora_ms: f64) -> bool {
        agora_ms >= self.devido - self.intervalo / 2.0
    }
    /// Sem quadro novo (tela parada): repetir o último agora? Chame a cada `intervalo_ms`.
    pub fn precisa_repetir(&self, agora_ms: f64) -> bool {
        agora_ms >= self.devido + self.intervalo / 2.0
    }
    /// Vai codificar um quadro agora: atualiza o ritmo e diz se ele deve ser quadro-chave.
    pub fn codificando(&mut self, agora_ms: f64) -> bool {
        self.devido = self.devido.max(agora_ms) + self.intervalo;
        let chave = self.forcar || agora_ms - self.ultima_chave >= 2000.0;
        if chave {
            self.ultima_chave = agora_ms;
        }
        self.forcar = false;
        chave
    }
    pub fn forcar_chave(&mut self) {
        self.forcar = true;
    }
}

/* ---------- ajudas ---------- */

/// Igual ao fitSize do renderer.js: cabe na resolução mantendo a proporção, nunca aumenta, dimensões pares.
pub fn caber(w: u32, h: u32, res: u32) -> (u32, u32) {
    let largura_max = match res {
        1080 => 1920.0,
        720 => 1280.0,
        _ => 854.0,
    };
    let escala = f64::min(1.0, f64::min(largura_max / w as f64, res as f64 / h as f64));
    let par = |v: f64| (((v * escala / 2.0).round() * 2.0) as u32).max(2);
    (par(w as f64), par(h as f64))
}

/// Garante SPS/PPS em todo quadro-chave (o protocolo exige): guarda os do último quadro-chave que trouxe e
/// completa os que vierem sem. Os dados são H.264 Annex B.
#[derive(Default)]
pub struct SpsPps(Vec<u8>);

impl SpsPps {
    pub fn completar(&mut self, chave: bool, dados: Vec<u8>) -> Vec<u8> {
        if !chave {
            return dados;
        }
        let (tem, params) = sps_pps_do_inicio(&dados);
        if tem {
            self.0 = params;
            return dados;
        }
        let mut v = Vec::with_capacity(self.0.len() + dados.len());
        v.extend_from_slice(&self.0);
        v.extend_from_slice(&dados);
        v
    }
}

/// Unidades NAL do começo do quadro até o primeiro pedaço de imagem: se tem SPS e PPS, e os dois (com código de início).
pub fn sps_pps_do_inicio(d: &[u8]) -> (bool, Vec<u8>) {
    let mut inicios = Vec::new();
    let mut i = 0;
    while i + 3 < d.len() {
        if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            let tipo = d[i + 3] & 0x1f;
            inicios.push((i + 3, tipo));
            if (1..=5).contains(&tipo) {
                break;
            }
            i += 3;
        }
        i += 1;
    }
    let mut params = Vec::new();
    let (mut sps, mut pps) = (false, false);
    for (k, &(ini, tipo)) in inicios.iter().enumerate() {
        if tipo == 7 || tipo == 8 {
            let fim = inicios.get(k + 1).map_or(d.len(), |&(p, _)| p - 3);
            let fim = if fim > ini && d[fim - 1] == 0 { fim - 1 } else { fim };
            params.extend_from_slice(&[0, 0, 0, 1]);
            params.extend_from_slice(&d[ini..fim]);
            sps |= tipo == 7;
            pps |= tipo == 8;
        }
    }
    (sps && pps, params)
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn comandos_do_app() {
        let c: Comando = serde_json::from_str(
            r#"{"cmd":"iniciar","fonte":{"id":"screen:0:0","display_id":"2528732444","limites":{"x":0,"y":0,"width":1920,"height":1080}},"res":1080,"fps":60,"bitrate":6000000}"#,
        )
        .unwrap();
        let Comando::Iniciar(o) = c else { panic!() };
        assert!(!o.fonte.e_janela());
        assert_eq!((o.res, o.fps, o.fonte.limites.unwrap().width), (1080, 60, 1920));
        let c: Comando = serde_json::from_str(r#"{"cmd":"trocar","fonte":{"id":"window:132456:0"},"res":720,"fps":30,"bitrate":2500000}"#).unwrap();
        let Comando::Trocar(o) = c else { panic!() };
        assert_eq!((o.fonte.e_janela(), o.fonte.numero()), (true, Some(132456)));
        assert_eq!(serde_json::from_str::<Comando>(r#"{"cmd":"chave"}"#).unwrap(), Comando::Chave);
        assert!(o.cursor); // sem "cursor": desenha
        let c: Comando = serde_json::from_str(
            r#"{"cmd":"iniciar","fonte":{"id":"screen:9:0","monitor":"\\\\.\\DISPLAY5"},"res":1080,"fps":60,"bitrate":12000000,"cursor":false}"#,
        )
        .unwrap();
        let Comando::Iniciar(o) = c else { panic!() };
        assert_eq!((o.fonte.monitor.as_deref(), o.cursor), (Some("\\\\.\\DISPLAY5"), false));
    }

    #[test]
    fn ritmo_como_o_renderer() {
        let mut r = Ritmo::new(30);
        assert!(r.aceita_novo(0.0));
        assert!(r.codificando(0.0)); // o primeiro é quadro-chave
        assert!(!r.aceita_novo(10.0)); // cedo demais
        assert!(r.aceita_novo(17.0)); // meio quadro de folga
        assert!(!r.codificando(17.0));
        assert!(!r.precisa_repetir(80.0));
        assert!(r.precisa_repetir(84.0)); // tela parada: repete
        assert!(r.codificando(2017.0)); // 2 s: quadro-chave
        r.forcar_chave();
        assert!(r.codificando(2100.0));
    }

    #[test]
    fn h264() {
        let q = vec![0, 0, 0, 1, 0x09, 0xf0, 0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 9];
        assert_eq!(sps_pps_do_inicio(&q), (true, vec![0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3]));
        let mut s = SpsPps::default();
        assert_eq!(s.completar(true, q.clone()), q);
        let sem = vec![0, 0, 0, 1, 0x65, 7];
        assert_eq!(s.completar(true, sem.clone())[..13], [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3]);
        assert_eq!(s.completar(false, vec![0, 0, 0, 1, 0x41]), vec![0, 0, 0, 1, 0x41]);
        assert_eq!(caber(1920, 1080, 720), (1280, 720));
        assert_eq!(caber(2560, 1080, 1080), (1920, 810));
    }
}
