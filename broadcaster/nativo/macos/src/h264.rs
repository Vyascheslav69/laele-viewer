// O VideoToolbox entrega H.264 em AVCC (cada NAL com o tamanho na frente) e o SPS/PPS à parte, no formato do
// CMSampleBuffer. O relay e a atividade querem Annex B (código de início na frente de cada NAL).

const INICIO: [u8; 4] = [0, 0, 0, 1];

/// `params` (SPS, PPS, sem código de início) seguidos das NALs de `avcc`, cujo tamanho vem em `tam` bytes
/// big-endian (1, 2 ou 4). `None` se o AVCC estiver quebrado.
pub fn annexb(params: &[&[u8]], avcc: &[u8], tam: usize) -> Option<Vec<u8>> {
    if !matches!(tam, 1 | 2 | 4) {
        return None;
    }
    let mut v = Vec::with_capacity(avcc.len() + 16 + params.iter().map(|p| p.len() + 4).sum::<usize>());
    for p in params {
        v.extend_from_slice(&INICIO);
        v.extend_from_slice(p);
    }
    let mut i = 0;
    while i < avcc.len() {
        let n = avcc.get(i..i + tam)?.iter().fold(0usize, |a, &b| a << 8 | b as usize);
        let nal = avcc.get(i + tam..i + tam + n)?;
        v.extend_from_slice(&INICIO);
        v.extend_from_slice(nal);
        i += tam + n;
    }
    Some(v)
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn avcc_vira_annexb() {
        let avcc = [0, 0, 0, 2, 0x65, 9, 0, 0, 0, 1, 0x41];
        assert_eq!(annexb(&[], &avcc, 4).unwrap(), [0, 0, 0, 1, 0x65, 9, 0, 0, 0, 1, 0x41]);
        assert_eq!(annexb(&[], &[0, 2, 0x65, 9], 2).unwrap(), [0, 0, 0, 1, 0x65, 9]);
    }

    #[test]
    fn sps_pps_na_frente_e_o_comum_reconhece() {
        let q = annexb(&[&[0x67, 1, 2], &[0x68, 3]], &[0, 0, 0, 2, 0x65, 9], 4).unwrap();
        assert_eq!(q, [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9]);
        assert_eq!(laele_comum::sps_pps_do_inicio(&q), (true, vec![0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3]));
    }

    #[test]
    fn avcc_quebrado() {
        assert_eq!(annexb(&[], &[0, 0, 0, 9, 0x65], 4), None); // tamanho maior que o resto
        assert_eq!(annexb(&[], &[0, 0], 4), None); // tamanho cortado
        assert_eq!(annexb(&[], &[1, 0x65], 3), None);
        assert_eq!(annexb(&[], &[], 4).unwrap(), Vec::<u8>::new());
    }
}
