// Pedaços sem sistema (testados em qualquer máquina): BGRA->NV12 com escala, achar o monitor de "screen:<n>:0" e o
// codec do evento "config" lido do SPS que o codificador gerou.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use laele_comum::Limites;

/// Um retângulo em pixels da tela X.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Retangulo {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Monitor do RandR: o `nome` é o átomo que o desktopCapturer do Chromium usa como n em "screen:<n>:0".
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Monitor {
    pub nome: u32,
    pub r: Retangulo,
}

/// Acha o monitor da fonte: pelo átomo (como o Chromium faz no X11), senão pelos limites que o app manda (em pixels ou
/// em DIP com escala uniforme), senão a tela inteira quando só há um monitor.
pub fn escolher_tela(n: Option<u64>, limites: Option<&Limites>, monitores: &[Monitor], raiz: Retangulo) -> Option<Retangulo> {
    if let Some(m) = monitores.iter().find(|m| Some(m.nome as u64) == n) {
        return Some(m.r);
    }
    if let Some(l) = limites.filter(|l| l.width > 0 && l.height > 0) {
        let perto = |a: f64, b: f64| (a - b).abs() <= 2.0;
        let achou = monitores.iter().find(|m| {
            let k = m.r.w as f64 / l.width as f64;
            perto(m.r.h as f64, l.height as f64 * k) && perto(m.r.x as f64, l.x as f64 * k) && perto(m.r.y as f64, l.y as f64 * k)
        });
        if let Some(m) = achou {
            return Some(m.r);
        }
    }
    match monitores {
        [] => Some(raiz),
        [m] => Some(m.r),
        _ => None,
    }
}

/// "avc1.PPCCLL" a partir do primeiro SPS do quadro-chave (o que o codificador escreveu de fato).
pub fn codec_do_sps(chave: &[u8]) -> Option<String> {
    let (tem, params) = laele_comum::sps_pps_do_inicio(chave);
    // params começa com 00 00 00 01 e o SPS (cabeçalho 0x67, profile_idc, restrições, level_idc).
    (tem && params.len() >= 8 && params[4] & 0x1f == 7).then(|| format!("avc1.{:02X}{:02X}{:02X}", params[5], params[6], params[7]))
}

/// Destino NV12: plano Y e plano UV intercalado, cada um com seu passo (pitch) em bytes.
pub struct Nv12<'a> {
    pub y: &'a mut [u8],
    pub passo_y: usize,
    pub uv: &'a mut [u8],
    pub passo_uv: usize,
    pub w: usize,
    pub h: usize,
}

// BT.709 faixa limitada, em ponto fixo /256 (o SPS não diz a cor, e o decodificador assume 709 em HD).
#[inline(always)]
fn luma(r: i32, g: i32, b: i32) -> u8 {
    ((47 * r + 157 * g + 16 * b + 128) >> 8) as u8 + 16
}
#[inline(always)]
fn croma(r: i32, g: i32, b: i32) -> (u8, u8) {
    // Com r, g, b em 0..=255 o resultado fica em 16..=240: não precisa limitar.
    let u = ((-26 * r - 86 * g + 112 * b + 128) >> 8) + 128;
    let v = ((112 * r - 102 * g - 10 * b + 128) >> 8) + 128;
    (u as u8, v as u8)
}

/// Converte BGRA/BGRX (`passo` bytes por linha) de `sw`x`sh` para NV12 do tamanho do destino, esticando se precisar
/// (igual ao drawImage do renderer.js). Escala bilinear, linha a linha; sem escala, leitura direta.
pub fn bgra_para_nv12(src: &[u8], sw: usize, sh: usize, passo: usize, d: &mut Nv12) {
    assert!(sw >= 1 && sh >= 1 && d.w % 2 == 0 && d.h % 2 == 0 && src.len() >= passo * (sh - 1) + sw * 4);
    let linha = |y: usize| &src[y * passo..y * passo + sw * 4];
    if sw == d.w && sh == d.h {
        for by in 0..d.h / 2 {
            par(linha(2 * by), linha(2 * by + 1), d, by);
        }
        return;
    }
    // Para cada coluna/linha do destino: pixel de origem e peso (0..256) do vizinho seguinte, amostrando no centro.
    let tabela = |dn: usize, sn: usize| -> Vec<(usize, usize, u32)> {
        (0..dn)
            .map(|i| {
                let c = ((i as f64 + 0.5) * sn as f64 / dn as f64 - 0.5).clamp(0.0, (sn - 1) as f64);
                (c as usize, (c as usize + 1).min(sn - 1), ((c - c.floor()) * 256.0) as u32)
            })
            .collect()
    };
    let (tx, ty) = (tabela(d.w, sw), tabela(d.h, sh));
    // Pixels como u32 (0xXXRRGGBB) e mistura de dois canais por vez (SWAR): pesos até 256 cabem em 32 bits.
    let pixels = |l: &[u8]| l.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect::<Vec<u32>>();
    let mistura = |a: u32, b: u32, f: u32| {
        let rb = (((a & 0xff00ff) * (256 - f) + (b & 0xff00ff) * f) >> 8) & 0xff00ff;
        let xg = (((a >> 8) & 0xff00ff) * (256 - f) + ((b >> 8) & 0xff00ff) * f) & 0xff00ff00;
        rb | xg
    };
    let mut vertical = vec![0u32; sw];
    let mut escalar = |y: usize, saida: &mut [u8]| {
        let (y0, y1, fy) = ty[y];
        // Primeiro mistura as duas linhas de origem (sequencial, vira SIMD), depois as colunas.
        for ((v, p), q) in vertical.iter_mut().zip(pixels(linha(y0))).zip(pixels(linha(y1))) {
            *v = mistura(p, q, fy);
        }
        for (o, &(x0, x1, fx)) in saida.chunks_exact_mut(4).zip(&tx) {
            o.copy_from_slice(&mistura(vertical[x0], vertical[x1], fx).to_le_bytes());
        }
    };
    let (mut l0, mut l1) = (vec![0u8; d.w * 4], vec![0u8; d.w * 4]);
    for by in 0..d.h / 2 {
        escalar(2 * by, &mut l0);
        escalar(2 * by + 1, &mut l1);
        par(&l0, &l1, d, by);
    }
}

/// Duas linhas BGRX da largura do destino viram duas linhas de Y e uma de UV (média de cada bloco 2x2).
/// Em passadas separadas e simples, para o compilador vetorizar.
#[inline(always)]
fn par(l0: &[u8], l1: &[u8], d: &mut Nv12, by: usize) {
    let w = d.w;
    let (l0, l1) = (&l0[..w * 4], &l1[..w * 4]);
    let (y0, resto) = d.y[2 * by * d.passo_y..].split_at_mut(d.passo_y);
    luma_linha(l0, &mut y0[..w]);
    luma_linha(l1, &mut resto[..w]);
    let uv = &mut d.uv[by * d.passo_uv..][..w];
    for ((p, q), c) in l0.chunks_exact(8).zip(l1.chunks_exact(8)).zip(uv.chunks_exact_mut(2)) {
        let soma = |i: usize| (p[i] as i32 + p[i + 4] as i32 + q[i] as i32 + q[i + 4] as i32 + 2) >> 2;
        let (u, v) = croma(soma(2), soma(1), soma(0));
        c[0] = u;
        c[1] = v;
    }
}

#[inline(always)]
fn luma_linha(bgrx: &[u8], y: &mut [u8]) {
    for (o, p) in y.iter_mut().zip(bgrx.chunks_exact(4)) {
        let p = u32::from_le_bytes([p[0], p[1], p[2], p[3]]) as i32;
        *o = luma(p >> 16 & 0xff, p >> 8 & 0xff, p & 0xff);
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn converte(src: &[u8], sw: usize, sh: usize, w: usize, h: usize) -> (Vec<u8>, Vec<u8>) {
        let (mut y, mut uv) = (vec![0; w * h], vec![0; w * h / 2]);
        bgra_para_nv12(src, sw, sh, sw * 4, &mut Nv12 { y: &mut y, passo_y: w, uv: &mut uv, passo_uv: w, w, h });
        (y, uv)
    }

    #[test]
    fn cores() {
        // branco, preto, vermelho e azul puros (BGRA).
        for (bgra, yuv) in [([255, 255, 255, 0], (235, 128, 128)), ([0, 0, 0, 0], (16, 128, 128)), ([0, 0, 255, 0], (63, 102, 240)), ([255, 0, 0, 0], (32, 240, 118))] {
            let src: Vec<u8> = bgra.repeat(4);
            let (y, uv) = converte(&src, 2, 2, 2, 2);
            assert_eq!((y[0], uv[0], uv[1]), yuv, "{bgra:?}");
            assert!(y.iter().all(|&v| v == y[0]));
        }
    }

    #[test]
    fn escala_e_passo() {
        // 4x2 metade preta/metade branca -> 2x2: um pixel de cada; a média do bloco fica no meio.
        let mut src = [0u8, 0, 0, 0].repeat(2);
        src.extend([255u8, 255, 255, 0].repeat(2));
        let src = [src.clone(), src].concat();
        let (y, uv) = converte(&src, 4, 2, 2, 2);
        assert_eq!(y, vec![16, 235, 16, 235]);
        assert_eq!(uv, vec![128, 128]);
        // destino com passo maior que a largura: não escreve fora da largura.
        let (mut y, mut uv) = (vec![7u8; 8 * 2], vec![7u8; 8]);
        bgra_para_nv12(&[255u8; 16], 2, 2, 8, &mut Nv12 { y: &mut y, passo_y: 8, uv: &mut uv, passo_uv: 8, w: 2, h: 2 });
        assert_eq!((&y[..3], y[8], y[10], uv[2]), (&[235u8, 235, 7][..], 235, 7, 7));
    }

    #[test]
    fn telas() {
        let raiz = Retangulo { x: 0, y: 0, w: 3840, h: 1080 };
        let a = Monitor { nome: 501, r: Retangulo { x: 0, y: 0, w: 1920, h: 1080 } };
        let b = Monitor { nome: 502, r: Retangulo { x: 1920, y: 0, w: 1920, h: 1080 } };
        let lim = |x, w| Limites { x, y: 0, width: w, height: w * 9 / 16 };
        assert_eq!(escolher_tela(Some(502), None, &[a, b], raiz), Some(b.r));
        assert_eq!(escolher_tela(Some(1), Some(&lim(1920, 1920)), &[a, b], raiz), Some(b.r));
        assert_eq!(escolher_tela(Some(1), Some(&lim(1280, 1280)), &[a, b], raiz), Some(b.r)); // DIP com escala 1,5
        assert_eq!(escolher_tela(Some(1), None, &[a, b], raiz), None);
        assert_eq!(escolher_tela(Some(0), None, &[a], raiz), Some(a.r));
        assert_eq!(escolher_tela(Some(0), None, &[], raiz), Some(raiz));
    }

    #[test]
    fn codec() {
        let q = [0, 0, 0, 1, 0x67, 0x64, 0x00, 0x2a, 9, 0, 0, 0, 1, 0x68, 1, 0, 0, 0, 1, 0x65, 1];
        assert_eq!(codec_do_sps(&q).as_deref(), Some("avc1.64002A"));
        assert_eq!(codec_do_sps(&q[13..]), None);
    }

    /// Custo da conversão na CPU: `cargo test --release -p laele-captura-linux -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn medir_conversao() {
        let src: Vec<u8> = (0..2560 * 1440 * 4).map(|i| (i * 7 % 251) as u8).collect();
        for (sw, sh, w, h) in [(1920, 1080, 1920, 1080), (2560, 1440, 1920, 1080), (1920, 1080, 1280, 720)] {
            let (mut y, mut uv) = (vec![0; w * h], vec![0; w * h / 2]);
            let t = std::time::Instant::now();
            for _ in 0..60 {
                bgra_para_nv12(&src, sw, sh, sw * 4, &mut Nv12 { y: &mut y, passo_y: w, uv: &mut uv, passo_uv: w, w, h });
            }
            eprintln!("{sw}x{sh} -> {w}x{h}: {:.2} ms por quadro", t.elapsed().as_secs_f64() * 1000.0 / 60.0);
        }
    }
}
