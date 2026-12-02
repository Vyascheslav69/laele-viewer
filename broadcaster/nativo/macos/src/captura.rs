// Captura pelo ScreenCaptureKit: o SCStream já entrega CVPixelBuffer NV12 no tamanho final (escala na GPU),
// e com a tela parada manda status "idle" sem imagem, então quem chama repete o último quadro.
use crate::Aviso;
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use laele_comum::{caber, Fonte};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, sel, AllocAnyThread, DefinedClass};
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CGRect};
use objc2_core_graphics::{
    kCGDisplayStreamYCbCrMatrix_ITU_R_709_2, kCGWindowBounds, CGDisplayCopyDisplayMode, CGDisplayMode,
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
use objc2_foundation::{NSArray, NSError, NSString};
use objc2_screen_capture_kit::*;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

/// Para passar objetos do ScreenCaptureKit e do CoreVideo entre threads (são seguros para isso, só não marcados).
pub struct Env<T>(pub T);
unsafe impl<T> Send for Env<T> {}

pub struct Ivars {
    tx: Sender<Aviso>,
    geracao: u64,
}

define_class!(
    // Recebe os quadros e o aviso de parada do SCStream (na fila dele).
    #[unsafe(super(NSObject))]
    #[name = "LaeleCapturaSaida"]
    #[ivars = Ivars]
    pub struct Saida;

    unsafe impl NSObjectProtocol for Saida {}

    unsafe impl SCStreamOutput for Saida {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        unsafe fn quadro(&self, _stream: &SCStream, amostra: &CMSampleBuffer, tipo: SCStreamOutputType) {
            if tipo != SCStreamOutputType::Screen || status(amostra) != Some(SCFrameStatus::Complete) {
                return; // Idle (nada mudou), Blank, Suspended...: fica o último quadro
            }
            if let Some(imagem) = amostra.image_buffer() {
                let _ = self.ivars().tx.send(Aviso::Quadro(self.ivars().geracao, Env(imagem)));
            }
        }
    }

    unsafe impl SCStreamDelegate for Saida {
        #[unsafe(method(stream:didStopWithError:))]
        unsafe fn parou(&self, _stream: &SCStream, erro: &NSError) {
            let _ = self.ivars().tx.send(Aviso::Parou(self.ivars().geracao, format!("captura parou: {}", erro.localizedDescription())));
        }
    }
);

fn status(amostra: &CMSampleBuffer) -> Option<SCFrameStatus> {
    unsafe {
        let chave = &*(SCStreamFrameInfoStatus as *const NSString as *const CFString);
        let infos = CFRetained::cast_unchecked::<CFArray<CFDictionary<CFString, CFNumber>>>(amostra.sample_attachments_array(false)?);
        Some(SCFrameStatus(infos.get(0)?.get(chave)?.as_isize()?))
    }
}

pub struct Captura {
    stream: Retained<SCStream>,
    _saida: Retained<Saida>,
    _fila: DispatchRetained<DispatchQueue>,
    /// Janela capturada (CGWindowID) e a escala de pontos para pixels da tela onde ela está.
    pub janela: Option<(u32, f64)>,
}

impl Captura {
    /// Abre a fonte já no tamanho de `caber`. Devolve a captura e o tamanho (largura, altura).
    pub fn abrir(fonte: &Fonte, res: u32, fps: u32, geracao: u64, tx: Sender<Aviso>) -> Result<(Self, u32, u32), String> {
        let conteudo = conteudo()?;
        let telas = unsafe { conteudo.displays() };
        let (filtro, janela, w, h) = if fonte.e_janela() {
            let id = fonte.numero().ok_or("id de janela inválido")? as u32;
            let j = unsafe { conteudo.windows() }
                .iter()
                .find(|j| unsafe { j.windowID() } == id)
                .ok_or("a janela não existe mais")?;
            let f = unsafe { j.frame() };
            let meio = (f.origin.x + f.size.width / 2.0, f.origin.y + f.size.height / 2.0);
            let tela = telas.iter().find(|t| dentro(unsafe { t.frame() }, meio)).or_else(|| telas.firstObject());
            let escala = tela.map_or(1.0, |t| escala(unsafe { t.displayID() }));
            let filtro = unsafe { SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &j) };
            (filtro, Some((id, escala)), f.size.width * escala, f.size.height * escala)
        } else {
            // O id da tela no desktopCapturer do Mac é o CGDirectDisplayID; os limites ficam de reserva.
            let id = fonte.display_id.as_deref().and_then(|d| d.parse::<u64>().ok()).or(fonte.numero());
            let t = telas
                .iter()
                .find(|t| Some(unsafe { t.displayID() } as u64) == id)
                .or_else(|| {
                    let l = fonte.limites.as_ref()?;
                    telas.iter().find(|t| {
                        let f = unsafe { t.frame() };
                        (f.origin.x, f.origin.y, f.size.width, f.size.height)
                            == (l.x as f64, l.y as f64, l.width as f64, l.height as f64)
                    })
                })
                .ok_or("a tela não existe mais")?;
            let filtro = unsafe { SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &t, &NSArray::new()) };
            let e = escala(unsafe { t.displayID() });
            (filtro, None, unsafe { t.width() } as f64 * e, unsafe { t.height() } as f64 * e)
        };
        let (w, h) = caber(w.round().max(2.0) as u32, h.round().max(2.0) as u32, res);

        let saida = Saida::alloc().set_ivars(Ivars { tx, geracao });
        let saida: Retained<Saida> = unsafe { msg_send![super(saida), init] };
        let fila = DispatchQueue::new("laele.captura", None);
        let stream = unsafe {
            SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filtro,
                &configuracao(w, h, fps),
                Some(ProtocolObject::from_ref(&*saida)),
            )
        };
        unsafe { stream.addStreamOutput_type_sampleHandlerQueue_error(ProtocolObject::from_ref(&*saida), SCStreamOutputType::Screen, Some(&fila)) }
            .map_err(|e| format!("addStreamOutput: {}", e.localizedDescription()))?;
        esperar(|bloco| unsafe { stream.startCaptureWithCompletionHandler(Some(bloco)) })
            .map_err(|e| format!("não deu para começar a captura: {e}"))?;
        Ok((Captura { stream, _saida: saida, _fila: fila, janela }, w, h))
    }

    /// Novo tamanho de saída (a janela mudou de tamanho), sem parar a captura.
    pub fn ajustar(&self, w: u32, h: u32, fps: u32) {
        let r = esperar(|bloco| unsafe { self.stream.updateConfiguration_completionHandler(&configuracao(w, h, fps), Some(bloco)) });
        if let Err(e) = r {
            eprintln!("updateConfiguration: {e}");
        }
    }
}

impl Drop for Captura {
    fn drop(&mut self) {
        unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
    }
}

fn configuracao(w: u32, h: u32, fps: u32) -> Retained<SCStreamConfiguration> {
    unsafe {
        let c = SCStreamConfiguration::new();
        c.setWidth(w as usize);
        c.setHeight(h as usize);
        c.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange); // NV12, direto para o VideoToolbox
        c.setColorMatrix(kCGDisplayStreamYCbCrMatrix_ITU_R_709_2);
        // Entrega o quadro novo logo (o dobro do fps), como os 120 quadros/s do Windows.
        c.setMinimumFrameInterval(CMTime::new(1, (fps * 2) as i32));
        // Fila pequena: o último quadro (para repetir) + até 3 no codificador + 1 sendo escrito.
        c.setQueueDepth(5);
        c.setShowsCursor(true);
        if c.respondsToSelector(sel!(setScalesToFit:)) {
            c.setScalesToFit(true); // macOS 14+; antes disso o tamanho da janela é acompanhado por `ajustar`
        }
        c
    }
}

/// Telas e janelas que dá para capturar. Sem permissão de Gravação de Tela, volta erro.
fn conteudo() -> Result<Retained<SCShareableContent>, String> {
    let (tx, rx) = mpsc::channel();
    let bloco = RcBlock::new(move |c: *mut SCShareableContent, e: *mut NSError| {
        let r = match unsafe { Retained::retain(c) } {
            Some(c) => Ok(Env(c)),
            None => Err(unsafe { e.as_ref() }.map_or("sem resposta".into(), |e| e.localizedDescription().to_string())),
        };
        let _ = tx.send(r);
    });
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&bloco) };
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(c)) => Ok(c.0),
        Ok(Err(e)) => Err(format!("ScreenCaptureKit não listou as telas: {e}")),
        Err(_) => Err("ScreenCaptureKit não respondeu em 5 s".into()),
    }
}

/// Chama uma função do ScreenCaptureKit que avisa o fim por um bloco com NSError, e espera (até 5 s).
fn esperar(chamar: impl FnOnce(&block2::DynBlock<dyn Fn(*mut NSError)>)) -> Result<(), String> {
    let (tx, rx) = mpsc::channel();
    let bloco = RcBlock::new(move |e: *mut NSError| {
        let _ = tx.send(unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string()));
    });
    chamar(&bloco);
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(None) => Ok(()),
        Ok(Some(e)) => Err(e),
        Err(_) => Err("sem resposta em 5 s".into()),
    }
}

/// Pixels por ponto da tela (2 nas telas Retina).
fn escala(tela: u32) -> f64 {
    let modo = CGDisplayCopyDisplayMode(tela);
    let (px, pt) = (CGDisplayMode::pixel_width(modo.as_deref()), CGDisplayMode::width(modo.as_deref()));
    if px > 0 && pt > 0 { px as f64 / pt as f64 } else { 1.0 }
}

fn dentro(f: CGRect, (x, y): (f64, f64)) -> bool {
    x >= f.origin.x && x < f.origin.x + f.size.width && y >= f.origin.y && y < f.origin.y + f.size.height
}

/// Tamanho atual da janela em pontos, ou `None` se ela foi fechada.
pub fn tamanho_da_janela(id: u32) -> Option<(f64, f64)> {
    let lista = CGWindowListCopyWindowInfo(CGWindowListOption::OptionIncludingWindow, id)?;
    let lista = unsafe { CFRetained::cast_unchecked::<CFArray<CFDictionary<CFString, CFDictionary>>>(lista) };
    let limites = lista.get(0)?.get(unsafe { kCGWindowBounds })?;
    let mut r = CGRect::default();
    unsafe { CGRectMakeWithDictionaryRepresentation(Some(&limites), &mut r) }.then_some((r.size.width, r.size.height))
}
