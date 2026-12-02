// O laço do ajudante: comandos do app, captura X11, conversão para NV12 e H.264 pelo VA-API, no ritmo do renderer.js.
use crate::puro::codec_do_sps;
use crate::va::{Codificador, Va};
use crate::x11::{Pegou, X11};
use laele_comum::{caber, comandos, config, erro, fim, indisponivel, pacote, pronto, Comando, Opcoes, Ritmo, SpsPps};
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

fn fatal(motivo: &str) -> ! {
    erro(motivo, true);
    std::process::exit(1);
}

pub fn rodar() {
    let env = |k| std::env::var(k).unwrap_or_default();
    // No Wayland os ids do desktopCapturer vêm do portal (PipeWire) e não apontam para nada que dê para abrir daqui.
    if env("XDG_SESSION_TYPE") == "wayland" || !env("WAYLAND_DISPLAY").is_empty() {
        indisponivel("Wayland: a fonte escolhida vem do portal e não dá para reaproveitar aqui");
    }
    let mut x = X11::conectar().unwrap_or_else(|e| indisponivel(&e));
    let va = Va::abrir().unwrap_or_else(|e| indisponivel(&e));
    pronto(&va.nome);
    eprintln!("laele-captura-linux: {}", va.nome);

    let rx = comandos();
    let mut inicio: Option<Instant> = None;
    let mut sessao: Option<Sessao> = None;
    loop {
        let comando = match &sessao {
            None => rx.recv().map_err(|_| TryRecvError::Disconnected),
            Some(_) => rx.try_recv(),
        };
        match comando {
            Ok(Comando::Iniciar(o) | Comando::Trocar(o)) => {
                drop(sessao.take()); // solta o codificador antigo antes de criar o novo
                let t0 = *inicio.get_or_insert_with(Instant::now);
                sessao = Some(Sessao::new(&va, &mut x, &o, t0).unwrap_or_else(|e| fatal(&e)));
                continue;
            }
            Ok(Comando::Chave) => {
                if let Some(s) = &mut sessao {
                    s.ritmo.forcar_chave();
                }
                continue;
            }
            Ok(Comando::Parar) | Err(TryRecvError::Disconnected) => break,
            Err(TryRecvError::Empty) => {}
        }
        let Some(s) = &mut sessao else { continue };
        if let Err(e) = s.passo(&mut x) {
            fatal(&e);
        }
        std::thread::sleep(Duration::from_secs_f64(s.ritmo.intervalo_ms() / 4000.0));
    }
    drop(sessao);
    fim();
}

struct Sessao<'a> {
    cod: Codificador<'a>,
    ritmo: Ritmo,
    sps: SpsPps,
    inicio: Instant,
    w: u32,
    h: u32,
    fps: u32,
    config_pendente: bool,
    tem_quadro: bool,
    avisou_sumiu: bool,
    proxima_captura: f64,
}

impl<'a> Sessao<'a> {
    fn new(va: &'a Va, x: &mut X11, o: &Opcoes, inicio: Instant) -> Result<Self, String> {
        x.escolher(&o.fonte)?;
        let (cw, ch) = x.tamanho().ok_or("a fonte não existe")?;
        let (w, h) = caber(cw.max(2), ch.max(2), o.res);
        let fps = if o.fps >= 60 { 60 } else { 30 };
        eprintln!("laele-captura-linux: {} {cw}x{ch} -> {w}x{h} {fps} fps {} bps", o.fonte.id, o.bitrate);
        let cod = Codificador::new(va, w, h, fps, o.bitrate)?;
        Ok(Sessao {
            cod,
            ritmo: Ritmo::new(fps),
            sps: SpsPps::default(),
            inicio,
            w,
            h,
            fps,
            config_pendente: true,
            tem_quadro: false,
            avisou_sumiu: false,
            proxima_captura: 0.0,
        })
    }

    fn agora(&self) -> f64 {
        self.inicio.elapsed().as_secs_f64() * 1000.0
    }

    /// Pega um quadro novo quando o ritmo aceita (no máximo um por intervalo); senão repete o último se a tela parou.
    fn passo(&mut self, x: &mut X11) -> Result<(), String> {
        let agora = self.agora();
        if agora >= self.proxima_captura && self.ritmo.aceita_novo(agora) {
            self.proxima_captura = agora + self.ritmo.intervalo_ms();
            match x.pegar() {
                Pegou::Nova(dados, sw, sh) => {
                    self.cod.escrever_bgrx(dados, sw, sh, sw * 4)?;
                    self.tem_quadro = true;
                    return self.enviar(self.agora());
                }
                Pegou::Sumiu if !self.avisou_sumiu => {
                    self.avisou_sumiu = true;
                    erro("a janela capturada foi fechada", false);
                }
                Pegou::Sumiu | Pegou::Igual => {}
            }
        }
        if self.tem_quadro && self.ritmo.precisa_repetir(agora) {
            return self.enviar(agora);
        }
        Ok(())
    }

    fn enviar(&mut self, agora: f64) -> Result<(), String> {
        let chave = self.ritmo.codificando(agora);
        let dados = self.sps.completar(chave, self.cod.codificar(chave)?);
        if self.config_pendente {
            // O primeiro é sempre quadro-chave; o codec sai do SPS que o driver escreveu de fato.
            let codec = codec_do_sps(&dados).ok_or("o driver VA-API não escreveu SPS/PPS no quadro-chave")?;
            config(&codec, self.w, self.h, self.fps);
            self.config_pendente = false;
        }
        pacote(chave, agora * 1000.0, &dados);
        Ok(())
    }
}
