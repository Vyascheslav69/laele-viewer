// laele-captura-windows: captura com a duplicação do DXGI (telas) ou Windows.Graphics.Capture (janelas), BGRA -> NV12 e escala no processador de vídeo do D3D11
// e H.264 no codificador de hardware pelo Media Foundation (NVENC/AMF/QSV). Contrato: docs/modulo-nativo.md.
// Base medida: spike/captura-windows (docs/migracao-rust.md, seção 11).
#[cfg(windows)]
mod captura;
#[cfg(windows)]
mod duplicacao;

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

/// O ponteiro que a duplicação de tela entrega (DXGI_OUTDUPL_POINTER_SHAPE_TYPE) em BGRA, e a altura de verdade.
/// shortcut: pixels que invertem o fundo (o I de texto) saem em cinza, visível no claro e no escuro; inverter de verdade
/// exige ler a imagem de volta da GPU a cada quadro.
#[allow(dead_code)]
pub fn ponteiro_bgra(tipo: u32, largura: usize, altura: usize, passo: usize, dados: &[u8]) -> Option<(Vec<u8>, usize)> {
    const INVERTE: [u8; 4] = [128, 128, 128, 255];
    const NADA: [u8; 4] = [0; 4];
    // Monocromático (1): duas máscaras de 1 bit empilhadas, AND e XOR. Cor (2): BGRA. Cor com máscara (4): alfa 0 = opaco.
    let alto = if tipo == 1 { altura / 2 } else { altura };
    let linha = if tipo == 1 { largura.div_ceil(8) } else { largura * 4 };
    if !matches!(tipo, 1 | 2 | 4) || largura == 0 || alto == 0 || passo < linha || dados.len() < passo * altura {
        return None;
    }
    let mut saida = Vec::with_capacity(largura * alto * 4);
    for y in 0..alto {
        for x in 0..largura {
            let pixel = if tipo == 1 {
                let bit = |y: usize| dados[y * passo + x / 8] & (0x80 >> (x % 8)) != 0;
                match (bit(y), bit(y + alto)) {
                    (false, false) => [0, 0, 0, 255],
                    (false, true) => [255; 4],
                    (true, false) => NADA,
                    (true, true) => INVERTE,
                }
            } else {
                let i = y * passo + x * 4;
                let p = [dados[i], dados[i + 1], dados[i + 2], dados[i + 3]];
                match (tipo, p) {
                    (2, _) => p,
                    (_, [b, g, r, 0]) => [b, g, r, 255],
                    (_, [0, 0, 0, _]) => NADA,
                    _ => INVERTE,
                }
            };
            saida.extend_from_slice(&pixel);
        }
    }
    Some((saida, alto))
}

/// Onde o ponteiro cai no vídeo: (parte visível dele, lugar na saída), como [esquerda, topo, direita, base]. None: fora da tela.
#[allow(dead_code)]
pub fn encaixar_ponteiro((x, y): (i32, i32), (w, h): (u32, u32), tela: (u32, u32), saida: (u32, u32)) -> Option<([i32; 4], [i32; 4])> {
    let eixo = |p: i32, n: u32, tela: u32, saida: u32| {
        let (ini, fim) = ((-p).max(0), (n as i32).min(tela as i32 - p));
        let na_saida = |v: i32| (v as f64 * saida as f64 / tela as f64).round() as i32;
        let (d_ini, d_fim) = (na_saida(p + ini), na_saida(p + fim));
        (ini < fim && d_ini < d_fim).then_some((ini, fim, d_ini, d_fim))
    };
    let (e, d, se, sd) = eixo(x, w, tela.0, saida.0)?;
    let (t, b, st, sb) = eixo(y, h, tela.1, saida.1)?;
    Some(([e, t, d, b], [se, st, sd, sb]))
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
    fn ponteiro_em_bgra() {
        // Monocromático 4x1 (AND 0011, XOR 0101): preto, branco, transparente, inverte.
        let mono = ponteiro_bgra(1, 4, 2, 1, &[0b0011_0000, 0b0101_0000]).unwrap();
        assert_eq!(mono, (vec![0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 0, 128, 128, 128, 255], 1));
        // Cor: igual, sem a sobra do fim de cada linha.
        assert_eq!(ponteiro_bgra(2, 1, 2, 6, &[1, 2, 3, 4, 9, 9, 5, 6, 7, 8, 9, 9]).unwrap(), (vec![1, 2, 3, 4, 5, 6, 7, 8], 2));
        // Cor com máscara: opaco, transparente, inverte.
        let masc = ponteiro_bgra(4, 3, 1, 12, &[1, 2, 3, 0, 0, 0, 0, 255, 255, 255, 255, 255]).unwrap();
        assert_eq!(masc.0, [1, 2, 3, 255, 0, 0, 0, 0, 128, 128, 128, 255]);
        // Tipo desconhecido ou dados curtos: nada, sem estourar.
        assert_eq!(ponteiro_bgra(3, 1, 1, 4, &[0; 4]), None);
        assert_eq!(ponteiro_bgra(2, 2, 2, 8, &[0; 15]), None);
    }

    #[test]
    fn ponteiro_no_lugar_e_cortado_na_borda() {
        let (tela, metade) = ((1920, 1080), (960, 540));
        assert_eq!(encaixar_ponteiro((100, 200), (32, 32), tela, metade), Some(([0, 0, 32, 32], [50, 100, 66, 116])));
        assert_eq!(encaixar_ponteiro((-8, 0), (32, 32), tela, tela), Some(([8, 0, 32, 32], [0, 0, 24, 32])));
        assert_eq!(encaixar_ponteiro((1910, 1070), (32, 32), tela, tela), Some(([0, 0, 10, 10], [1910, 1070, 1920, 1080])));
        assert_eq!(encaixar_ponteiro((1920, 0), (32, 32), tela, tela), None);
        assert_eq!(encaixar_ponteiro((-32, 0), (32, 32), tela, tela), None);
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
