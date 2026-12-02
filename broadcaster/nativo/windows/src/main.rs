// laele-captura-windows: captura com Windows.Graphics.Capture, BGRA -> NV12 e escala no processador de vídeo do D3D11
// e H.264 no codificador de hardware pelo Media Foundation (NVENC/AMF/QSV). Contrato: docs/modulo-nativo.md.
// Base medida: spike/captura-windows (docs/migracao-rust.md, seção 11).
#[cfg(windows)]
mod captura;

#[cfg(windows)]
fn main() {
    if let Err(e) = captura::rodar() {
        laele_comum::erro(&format!("{e}"), true);
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    laele_comum::indisponivel("este executável é só para Windows");
}

/// Um monitor como o Windows descreve: retângulo físico [x, y, largura, altura], escala (DPI / 96) e se é o principal.
#[allow(dead_code)]
#[derive(Clone)]
pub struct Monitor {
    pub rect: [i32; 4],
    pub escala: f64,
    pub principal: bool,
}

/// Qual monitor é a tela que o app mandou. Os limites vêm do `screen.getAllDisplays()` do Electron, em pixels
/// lógicos (DIP): primeiro o retângulo exato (escala 100%), depois o retângulo dividido pela escala, depois só o
/// tamanho (se um único monitor bate; a origem em DIP das telas secundárias não segue uma regra simples). Senão, o principal.
#[allow(dead_code)]
pub fn escolher_monitor(monitores: &[Monitor], limites: Option<&laele_comum::Limites>) -> usize {
    let perto = |a: i32, e: f64, b: i32| (a as f64 / e - b as f64).abs() <= 2.0;
    let achado = limites.and_then(|l| {
        let alvo = [l.x, l.y, l.width, l.height];
        let mesmo_tamanho = |m: &Monitor| perto(m.rect[2], m.escala, l.width) && perto(m.rect[3], m.escala, l.height);
        monitores
            .iter()
            .position(|m| m.rect == alvo)
            .or_else(|| monitores.iter().position(|m| mesmo_tamanho(m) && perto(m.rect[0], m.escala, l.x) && perto(m.rect[1], m.escala, l.y)))
            .or_else(|| match monitores.iter().filter(|m| mesmo_tamanho(m)).count() {
                1 => monitores.iter().position(mesmo_tamanho),
                _ => None,
            })
    });
    achado.or_else(|| monitores.iter().position(|m| m.principal)).unwrap_or(0)
}

#[cfg(test)]
mod testes {
    use super::*;
    use laele_comum::Limites;

    fn m(rect: [i32; 4], escala: f64, principal: bool) -> Monitor {
        Monitor { rect, escala, principal }
    }
    fn l(x: i32, y: i32, width: i32, height: i32) -> Limites {
        Limites { x, y, width, height }
    }

    #[test]
    fn acha_o_monitor_pelos_limites() {
        // Dois monitores 100%: o segundo à direita.
        let dois = [m([0, 0, 1920, 1080], 1.0, true), m([1920, 0, 2560, 1440], 1.0, false)];
        assert_eq!(escolher_monitor(&dois, Some(&l(1920, 0, 2560, 1440))), 1);
        assert_eq!(escolher_monitor(&dois, Some(&l(0, 0, 1920, 1080))), 0);
        // Sem limites ou nada bate: o principal.
        assert_eq!(escolher_monitor(&dois, None), 0);
        assert_eq!(escolher_monitor(&dois, Some(&l(5000, 0, 800, 600))), 0);
        let principal_segundo = [m([-1920, 0, 1920, 1080], 1.0, false), m([0, 0, 1920, 1080], 1.0, true)];
        assert_eq!(escolher_monitor(&principal_segundo, Some(&l(9, 9, 9, 9))), 1);
        assert_eq!(escolher_monitor(&principal_segundo, Some(&l(-1920, 0, 1920, 1080))), 0);
        // Principal a 150%: o Electron diz 1280x720 em DIP.
        let escalado = [m([0, 0, 1920, 1080], 1.5, true), m([1920, 0, 1920, 1080], 1.0, false)];
        assert_eq!(escolher_monitor(&escalado, Some(&l(0, 0, 1280, 720))), 0);
        // O secundário a 100% fica em x=1280 no DIP do Electron: bate pelo tamanho, que só ele tem.
        assert_eq!(escolher_monitor(&escalado, Some(&l(1280, 0, 1920, 1080))), 1);
        // Mesmo tamanho nos dois e a origem não bate: o principal.
        let iguais = [m([0, 0, 1920, 1080], 1.0, true), m([1920, 0, 1920, 1080], 1.0, false)];
        assert_eq!(escolher_monitor(&iguais, Some(&l(1280, 0, 1920, 1080))), 0);
    }
}
