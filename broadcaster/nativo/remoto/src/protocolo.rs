// O que chega do app pela entrada padrão (uma linha JSON por comando) e a tabela de teclas.
// A entrada vem de quem controla pelo site (activity/acesso.js), passando pelo relay e pelo app: tudo aqui é
// conferido antes de virar mouse, teclado ou controle no PC.
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum Comando {
    /// Cria (ou troca) a tela virtual neste tamanho e a deixa como tela principal.
    Tela { largura: u32, altura: u32, fps: u32 },
    /// Tira a tela virtual e devolve a tela principal de antes.
    SemTela,
    /// Eventos de entrada de quem controla.
    In { e: Vec<serde_json::Value> },
    /// Solta tudo, tira a tela virtual e sai.
    Parar,
}

/// Um evento de entrada (protocolo em activity/acesso.js).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(tag = "t")]
pub enum Evento {
    /// Mouse na posição x, y (0 a 1 sobre a tela).
    #[serde(rename = "m")]
    Mover { x: f64, y: f64 },
    /// Mouse andou x, y pixels.
    #[serde(rename = "r")]
    Andar { x: i32, y: i32 },
    /// Botão b apertado (d = 1) ou solto (d = 0).
    #[serde(rename = "b")]
    Botao { b: u8, d: u8 },
    /// Rodinha em 1/120 de clique.
    #[serde(rename = "w")]
    Rodinha { x: i32, y: i32 },
    /// Tecla física (KeyboardEvent.code).
    #[serde(rename = "k")]
    Tecla { c: String, d: u8 },
    /// Controle i (0 a 3), no formato do XInput.
    #[serde(rename = "g")]
    Controle { i: u8, b: u16, lx: i16, ly: i16, rx: i16, ry: i16, lt: u8, rt: u8 },
    #[serde(rename = "g-")]
    ControleSaiu { i: u8 },
    /// Texto do teclado do celular (letras com acento, emoji), digitado no PC como caracteres, sem depender do layout.
    #[serde(rename = "txt")]
    Texto { s: String },
    #[serde(rename = "solta")]
    Solta,
}

impl Evento {
    /// Lê e confere um evento; fora do formato ou dos limites vira None (ignorado).
    pub fn ler(v: serde_json::Value) -> Option<Evento> {
        let e: Evento = serde_json::from_value(v).ok()?;
        let ok = match &e {
            Evento::Mover { x, y } => (0.0..=1.0).contains(x) && (0.0..=1.0).contains(y),
            Evento::Andar { x, y } => x.abs() <= 4000 && y.abs() <= 4000,
            Evento::Botao { b, d } => *b <= 4 && *d <= 1,
            Evento::Rodinha { x, y } => x.abs() <= 12_000 && y.abs() <= 12_000,
            Evento::Tecla { c, d } => *d <= 1 && tecla(c).is_some(),
            Evento::Controle { i, .. } | Evento::ControleSaiu { i } => *i <= 3,
            Evento::Texto { s } => !s.is_empty() && s.chars().count() <= 64 && !s.chars().any(char::is_control),
            Evento::Solta => true,
        };
        ok.then_some(e)
    }
}

/// Posição de 0 a 1 numa tela -> pixel no retângulo [x, y, largura, altura].
pub fn no_retangulo(x: f64, y: f64, r: [i32; 4]) -> (i32, i32) {
    let px = r[0] + (x * (r[2] - 1).max(0) as f64).round() as i32;
    let py = r[1] + (y * (r[3] - 1).max(0) as f64).round() as i32;
    (px, py)
}

/// Pixel da área de trabalho virtual (todas as telas) -> 0..65535, como o SendInput absoluto pede.
pub fn normalizar(p: i32, inicio: i32, tamanho: i32) -> i32 {
    if tamanho <= 1 {
        return 0;
    }
    (((p - inicio) as i64 * 65535) / (tamanho as i64 - 1)).clamp(0, 65535) as i32
}

/// Tamanho da tela virtual: no máximo 1080p mantendo a proporção de quem controla (igual a comum::caber), par e
/// dentro do que o driver aceita (640x480 a 7680x4320).
pub fn tamanho_da_tela(largura: u32, altura: u32) -> (u32, u32) {
    let escala = f64::min(1.0, f64::min(1920.0 / largura.max(1) as f64, 1080.0 / altura.max(1) as f64));
    let par = |v: u32, min: u32| ((((v as f64 * escala) / 2.0).round() as u32) * 2).max(min);
    (par(largura, 640), par(altura, 480))
}

/// Código da tecla física (KeyboardEvent.code) -> código de varredura (conjunto 1) e se é "estendida" (prefixo E0).
/// O layout do teclado do PC decide o caractere: um ABNT2 dos dois lados digita igual.
pub fn tecla(code: &str) -> Option<(u16, bool)> {
    let n = |sc: u16| Some((sc, false));
    let e = |sc: u16| Some((sc, true));
    let letras = "QWERTYUIOP\0\0\0\0ASDFGHJKL\0\0\0\0\0ZXCVBNM";
    if let Some(l) = code.strip_prefix("Key") {
        let c = l.chars().next().filter(|c| c.is_ascii_uppercase() && l.len() == 1)?;
        return letras.find(c).map(|i| {
            // Linhas do teclado: Q começa em 0x10, A em 0x1E, Z em 0x2C.
            let i = i as u16;
            match i {
                0..=9 => (0x10 + i, false),
                14..=22 => (0x1E + i - 14, false),
                _ => (0x2C + i - 28, false),
            }
        });
    }
    if let Some(d) = code.strip_prefix("Digit") {
        let d: u16 = d.parse().ok().filter(|d| *d <= 9)?;
        return n(if d == 0 { 0x0B } else { 0x01 + d });
    }
    if let Some(f) = code.strip_prefix('F') {
        if let Ok(f) = f.parse::<u16>() {
            return match f {
                1..=10 => n(0x3A + f),
                11 => n(0x57),
                12 => n(0x58),
                13..=23 => n(0x64 + f - 13),
                24 => n(0x76),
                _ => None,
            };
        }
    }
    if let Some(d) = code.strip_prefix("Numpad") {
        if let Ok(d) = d.parse::<u16>() {
            return [0x52, 0x4F, 0x50, 0x51, 0x4B, 0x4C, 0x4D, 0x47, 0x48, 0x49].get(d as usize).map(|&sc| (sc, false));
        }
    }
    match code {
        "Escape" => n(0x01),
        "Minus" => n(0x0C),
        "Equal" => n(0x0D),
        "Backspace" => n(0x0E),
        "Tab" => n(0x0F),
        "BracketLeft" => n(0x1A),
        "BracketRight" => n(0x1B),
        "Enter" => n(0x1C),
        "ControlLeft" => n(0x1D),
        "Semicolon" => n(0x27),
        "Quote" => n(0x28),
        "Backquote" => n(0x29),
        "ShiftLeft" => n(0x2A),
        "Backslash" => n(0x2B),
        "Comma" => n(0x33),
        "Period" => n(0x34),
        "Slash" => n(0x35),
        "ShiftRight" => n(0x36),
        "NumpadMultiply" => n(0x37),
        "AltLeft" => n(0x38),
        "Space" => n(0x39),
        "CapsLock" => n(0x3A),
        "Pause" => n(0x45),
        "ScrollLock" => n(0x46),
        "NumpadSubtract" => n(0x4A),
        "NumpadAdd" => n(0x4E),
        "NumpadDecimal" => n(0x53),
        "IntlBackslash" => n(0x56),
        "NumpadEqual" => n(0x59),
        "KanaMode" => n(0x70),
        "IntlRo" => n(0x73), // ABNT2: a tecla "/?" ao lado do Shift direito
        "Convert" => n(0x79),
        "NonConvert" => n(0x7B),
        "IntlYen" => n(0x7D),
        "NumpadComma" => n(0x7E), // ABNT2: o "." do teclado numérico
        "MediaTrackPrevious" => e(0x10),
        "MediaTrackNext" => e(0x19),
        "NumpadEnter" => e(0x1C),
        "ControlRight" => e(0x1D),
        "AudioVolumeMute" => e(0x20),
        "MediaPlayPause" => e(0x22),
        "MediaStop" => e(0x24),
        "AudioVolumeDown" => e(0x2E),
        "AudioVolumeUp" => e(0x30),
        "NumpadDivide" => e(0x35),
        "PrintScreen" => e(0x37),
        "AltRight" => e(0x38),
        "NumLock" => e(0x45),
        "Home" => e(0x47),
        "ArrowUp" => e(0x48),
        "PageUp" => e(0x49),
        "ArrowLeft" => e(0x4B),
        "ArrowRight" => e(0x4D),
        "End" => e(0x4F),
        "ArrowDown" => e(0x50),
        "PageDown" => e(0x51),
        "Insert" => e(0x52),
        "Delete" => e(0x53),
        "MetaLeft" | "OSLeft" => e(0x5B),
        "MetaRight" | "OSRight" => e(0x5C),
        "ContextMenu" => e(0x5D),
        _ => None,
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use serde_json::json;

    #[test]
    fn teclas() {
        assert_eq!(tecla("KeyQ"), Some((0x10, false)));
        assert_eq!(tecla("KeyP"), Some((0x19, false)));
        assert_eq!(tecla("KeyA"), Some((0x1E, false)));
        assert_eq!(tecla("KeyL"), Some((0x26, false)));
        assert_eq!(tecla("KeyZ"), Some((0x2C, false)));
        assert_eq!(tecla("KeyM"), Some((0x32, false)));
        assert_eq!(tecla("Digit1"), Some((0x02, false)));
        assert_eq!(tecla("Digit0"), Some((0x0B, false)));
        assert_eq!(tecla("F1"), Some((0x3B, false)));
        assert_eq!(tecla("F10"), Some((0x44, false)));
        assert_eq!(tecla("F12"), Some((0x58, false)));
        assert_eq!(tecla("Numpad7"), Some((0x47, false)));
        assert_eq!(tecla("Numpad0"), Some((0x52, false)));
        assert_eq!(tecla("ArrowUp"), Some((0x48, true)));
        assert_eq!(tecla("MetaLeft"), Some((0x5B, true)));
        assert_eq!(tecla("KeyAA"), None);
        assert_eq!(tecla("Keya"), None);
        assert_eq!(tecla("Digit10"), None);
        assert_eq!(tecla("Hack"), None);
    }

    #[test]
    fn eventos() {
        assert_eq!(Evento::ler(json!({ "t": "m", "x": 0.5, "y": 1 })), Some(Evento::Mover { x: 0.5, y: 1.0 }));
        assert_eq!(Evento::ler(json!({ "t": "m", "x": 1.5, "y": 0 })), None);
        assert_eq!(Evento::ler(json!({ "t": "txt", "s": "ação 😀" })), Some(Evento::Texto { s: "ação 😀".into() }));
        assert_eq!(Evento::ler(json!({ "t": "txt", "s": "a\nb" })), None);
        assert_eq!(Evento::ler(json!({ "t": "txt", "s": "" })), None);
        assert_eq!(Evento::ler(json!({ "t": "txt", "s": "x".repeat(65) })), None);
        assert_eq!(Evento::ler(json!({ "t": "r", "x": -3, "y": 7 })), Some(Evento::Andar { x: -3, y: 7 }));
        assert_eq!(Evento::ler(json!({ "t": "r", "x": 99999, "y": 0 })), None);
        assert_eq!(Evento::ler(json!({ "t": "b", "b": 2, "d": 1 })), Some(Evento::Botao { b: 2, d: 1 }));
        assert_eq!(Evento::ler(json!({ "t": "b", "b": 9, "d": 1 })), None);
        assert_eq!(Evento::ler(json!({ "t": "k", "c": "KeyA", "d": 0 })), Some(Evento::Tecla { c: "KeyA".into(), d: 0 }));
        assert_eq!(Evento::ler(json!({ "t": "k", "c": "Nada", "d": 0 })), None);
        assert_eq!(Evento::ler(json!({ "t": "g", "i": 0, "b": 4096, "lx": 0, "ly": -32768, "rx": 32767, "ry": 0, "lt": 255, "rt": 0 })).is_some(), true);
        assert_eq!(Evento::ler(json!({ "t": "g", "i": 7, "b": 0, "lx": 0, "ly": 0, "rx": 0, "ry": 0, "lt": 0, "rt": 0 })), None);
        assert_eq!(Evento::ler(json!({ "t": "g", "i": 0, "b": 0, "lx": 40000, "ly": 0, "rx": 0, "ry": 0, "lt": 0, "rt": 0 })), None);
        assert_eq!(Evento::ler(json!({ "t": "solta" })), Some(Evento::Solta));
        assert_eq!(Evento::ler(json!({ "t": "rm -rf" })), None);
        let c: Comando = serde_json::from_str(r#"{"cmd":"tela","largura":1920,"altura":1080,"fps":60}"#).unwrap();
        assert_eq!(c, Comando::Tela { largura: 1920, altura: 1080, fps: 60 });
        assert_eq!(serde_json::from_str::<Comando>(r#"{"cmd":"sem-tela"}"#).unwrap(), Comando::SemTela);
        let c: Comando = serde_json::from_str(r#"{"cmd":"in","e":[{"t":"solta"}]}"#).unwrap();
        assert!(matches!(c, Comando::In { e } if e.len() == 1));
    }

    #[test]
    fn contas() {
        assert_eq!(no_retangulo(0.0, 0.0, [1920, 0, 1280, 720]), (1920, 0));
        assert_eq!(no_retangulo(1.0, 1.0, [1920, 0, 1280, 720]), (3199, 719));
        assert_eq!(normalizar(0, 0, 1920), 0);
        assert_eq!(normalizar(1919, 0, 1920), 65535);
        assert_eq!(normalizar(-1920, -1920, 3840), 0);
        assert_eq!(normalizar(5000, 0, 1920), 65535);
        assert_eq!(tamanho_da_tela(2560, 1440), (1920, 1080));
        assert_eq!(tamanho_da_tela(1366, 768), (1366, 768));
        assert_eq!(tamanho_da_tela(2400, 1080), (1920, 864));
        assert_eq!(tamanho_da_tela(390, 844), (640, 844)); // celular em pé: o driver pede no mínimo 640 de largura
    }
}
