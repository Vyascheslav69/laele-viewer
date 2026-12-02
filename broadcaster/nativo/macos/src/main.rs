// laele-captura para macOS: ScreenCaptureKit (captura NV12 já no tamanho final) + VideoToolbox (H.264 por
// hardware). Contrato: docs/modulo-nativo.md. Fora do Mac (e em Mac sem ScreenCaptureKit ou sem permissão de
// Gravação de Tela) responde "indisponivel" e o app fica no WebCodecs.
#[cfg(any(target_os = "macos", test))]
mod h264;

#[cfg(not(target_os = "macos"))]
fn main() {
    laele_comum::indisponivel("este binário é só para macOS");
}

#[cfg(target_os = "macos")]
mod captura;
#[cfg(target_os = "macos")]
mod codificador;
#[cfg(target_os = "macos")]
fn main() {
    mac::rodar();
}

#[cfg(target_os = "macos")]
pub enum Aviso {
    Comando(laele_comum::Comando),
    /// Quadro novo da captura (com a geração dela, para ignorar o que chega de uma captura já trocada).
    Quadro(u64, captura::Env<objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>>),
    Parou(u64, String),
}

#[cfg(target_os = "macos")]
mod mac {
    use crate::captura::{tamanho_da_janela, Captura};
    use crate::codificador::Codificador;
    use crate::Aviso;
    use laele_comum::{caber, Comando, Opcoes, Ritmo};
    use objc2_core_foundation::CFRetained;
    use objc2_core_video::CVPixelBuffer;
    use std::sync::mpsc::{self, RecvTimeoutError, Sender};
    use std::time::{Duration, Instant};

    struct Sessao {
        opcoes: Opcoes,
        captura: Option<Captura>, // None: a fonte sumiu, segue repetindo o último quadro
        codificador: Codificador,
        ritmo: Ritmo,
        ultimo: Option<CFRetained<CVPixelBuffer>>,
    }

    pub fn rodar() {
        if objc2::runtime::AnyClass::get(c"SCStream").is_none() {
            laele_comum::indisponivel("macOS sem ScreenCaptureKit (precisa do 12.3 ou mais novo)");
        }
        // A permissão é do app que abriu o ajudante (o laele viewer), não deste binário.
        if !objc2_core_graphics::CGPreflightScreenCaptureAccess() {
            laele_comum::indisponivel("sem permissão de Gravação de Tela");
        }
        match Codificador::novo(1280, 720, 30, 2_500_000) {
            Ok(c) => laele_comum::pronto(c.nome),
            Err(e) => laele_comum::indisponivel(&format!("sem H.264 por hardware no VideoToolbox: {e}")),
        }

        let (tx, rx) = mpsc::channel();
        let entrada = tx.clone();
        std::thread::spawn(move || {
            for c in laele_comum::comandos() {
                if entrada.send(Aviso::Comando(c)).is_err() {
                    break;
                }
            }
        });

        let mut inicio = Instant::now(); // timestamps e ritmo contam do primeiro "iniciar"
        let ms = |inicio: Instant| inicio.elapsed().as_secs_f64() * 1000.0;
        let mut sessao: Option<Sessao> = None;
        let mut geracao = 0u64;
        let mut tique = 0.0; // próximo tique do relógio que repete o último quadro
        let mut olhar_janela = 0.0;

        loop {
            let espera = sessao.as_ref().map_or(3_600_000.0, |_| (tique - ms(inicio)).max(0.0));
            match rx.recv_timeout(Duration::from_secs_f64(espera / 1000.0)) {
                Ok(Aviso::Comando(Comando::Iniciar(o) | Comando::Trocar(o))) => {
                    geracao += 1;
                    if sessao.is_none() {
                        inicio = Instant::now();
                        tique = 0.0;
                    }
                    drop(sessao.take()); // solta a captura e o codificador antigos (os pacotes pendentes saem antes do config)
                    match abrir(o, geracao, tx.clone()) {
                        Ok(s) => sessao = Some(s),
                        // Sem a sessão antiga não há o que repetir: o app volta ao WebCodecs.
                        Err(e) => {
                            laele_comum::erro(&e, true);
                            std::process::exit(1);
                        }
                    }
                }
                Ok(Aviso::Comando(Comando::Chave)) => {
                    if let Some(s) = &mut sessao {
                        s.ritmo.forcar_chave();
                    }
                }
                Ok(Aviso::Comando(Comando::Parar)) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Aviso::Quadro(g, quadro)) => {
                    if let Some(s) = sessao.as_mut().filter(|_| g == geracao) {
                        let agora = ms(inicio);
                        if s.ritmo.aceita_novo(agora) {
                            codificar(s, &quadro.0, agora, inicio);
                        }
                        s.ultimo = Some(quadro.0);
                    }
                }
                Ok(Aviso::Parou(g, msg)) => {
                    if let Some(s) = sessao.as_mut().filter(|s| g == geracao && s.captura.is_some()) {
                        s.captura = None;
                        laele_comum::erro(&msg, false);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
            }

            let Some(s) = sessao.as_mut() else { continue };
            let agora = ms(inicio);
            if agora >= tique {
                tique = (tique + s.ritmo.intervalo_ms()).max(agora);
                if let Some(q) = s.ultimo.clone() {
                    if s.ritmo.precisa_repetir(agora) {
                        codificar(s, &q, agora, inicio); // tela parada (ScreenCaptureKit em "idle"): repete
                    }
                }
            }
            if agora >= olhar_janela {
                olhar_janela = agora + 1000.0;
                acompanhar_janela(s);
            }
        }
        drop(sessao);
        laele_comum::fim();
    }

    fn abrir(o: Opcoes, geracao: u64, tx: Sender<Aviso>) -> Result<Sessao, String> {
        let fps = o.fps;
        let (captura, w, h) = Captura::abrir(&o.fonte, o.res, fps, geracao, tx)?;
        let codificador = Codificador::novo(w, h, fps, o.bitrate)?;
        laele_comum::config(codificador.codec, w, h, fps);
        Ok(Sessao { opcoes: o, captura: Some(captura), codificador, ritmo: Ritmo::new(fps), ultimo: None })
    }

    fn codificar(s: &mut Sessao, quadro: &CVPixelBuffer, agora: f64, inicio: Instant) {
        if s.codificador.ocupado() || !s.codificador.serve(quadro) {
            return;
        }
        let chave = s.ritmo.codificando(agora);
        s.codificador.codificar(quadro, inicio.elapsed().as_micros() as i64, chave);
    }

    /// Janela fechada: erro não fatal e continua repetindo. Janela de outro tamanho: reescala para caber.
    fn acompanhar_janela(s: &mut Sessao) {
        let Some((id, escala)) = s.captura.as_ref().and_then(|c| c.janela) else { return };
        let Some((pw, ph)) = tamanho_da_janela(id) else {
            s.captura = None;
            laele_comum::erro("a janela foi fechada", false);
            return;
        };
        let (w, h) = caber((pw * escala).round().max(2.0) as u32, (ph * escala).round().max(2.0) as u32, s.opcoes.res);
        if (w, h) == (s.codificador.largura, s.codificador.altura) {
            return;
        }
        match Codificador::novo(w, h, s.opcoes.fps, s.opcoes.bitrate) {
            Ok(c) => {
                s.codificador = c; // o antigo termina a fila dele antes do config novo
                laele_comum::config(s.codificador.codec, w, h, s.opcoes.fps);
                s.captura.as_ref().unwrap().ajustar(w, h, s.opcoes.fps);
                s.ritmo.forcar_chave();
                s.ultimo = None;
            }
            Err(e) => eprintln!("janela mudou de tamanho e o codificador novo falhou: {e}"),
        }
    }
}
