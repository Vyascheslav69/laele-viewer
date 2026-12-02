// H.264 por hardware no VideoToolbox: tempo real, sem reordenar quadros, perfil High (senão Main/Baseline),
// bitrate fixo e quadro-chave quando o Ritmo pede. A saída (AVCC) vira Annex B com SPS/PPS em todo quadro-chave.
use crate::h264;
use block2::RcBlock;
use laele_comum::SpsPps;
use objc2_core_foundation::{CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    kCMSampleAttachmentKey_NotSync, kCMTimeInvalid, kCMVideoCodecType_H264, CMFormatDescription, CMSampleBuffer, CMTime,
    CMVideoFormatDescriptionGetH264ParameterSetAtIndex,
};
use objc2_core_video::{CVPixelBuffer, CVPixelBufferGetHeight, CVPixelBufferGetWidth};
use objc2_video_toolbox::*;
use std::ptr::{null, null_mut, NonNull};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

type Saida = RcBlock<dyn Fn(i32, VTEncodeInfoFlags, *mut CMSampleBuffer)>;

pub struct Codificador {
    sessao: CFRetained<VTCompressionSession>,
    saida: Saida,
    pendentes: Arc<AtomicUsize>,
    pub largura: u32,
    pub altura: u32,
    /// Para o evento "config": o perfil que o codificador aceitou.
    pub codec: &'static str,
    /// Para o evento "pronto".
    pub nome: &'static str,
}

impl Codificador {
    pub fn novo(largura: u32, altura: u32, fps: u32, bitrate: u32) -> Result<Self, String> {
        // Primeiro o modo de baixa latência (macOS 11.3+); se o codificador recusar, o normal em tempo real.
        let (sessao, nome) = match criar(largura, altura, true) {
            Ok(s) => (s, "VideoToolbox H.264 (hardware, baixa latência)"),
            Err(e) => {
                eprintln!("VideoToolbox sem modo de baixa latência ({e}), tentando o normal");
                (criar(largura, altura, false)?, "VideoToolbox H.264 (hardware)")
            }
        };
        let s: &CFType = &sessao;
        let perfis = unsafe {
            [
                (kVTProfileLevel_H264_High_AutoLevel, "avc1.64002A"),
                (kVTProfileLevel_H264_ConstrainedHigh_AutoLevel, "avc1.64002A"), // o que o modo de baixa latência dá
                (kVTProfileLevel_H264_Main_AutoLevel, "avc1.4D402A"),
                (kVTProfileLevel_H264_Baseline_AutoLevel, "avc1.42E02A"),
            ]
        };
        let codec = perfis
            .iter()
            .find(|(p, _)| por(s, unsafe { kVTCompressionPropertyKey_ProfileLevel }, p, false))
            .ok_or("o codificador não aceitou nenhum perfil H.264")?
            .1;
        let sim = CFBoolean::new(true);
        let nao = CFBoolean::new(false);
        unsafe {
            por(s, kVTCompressionPropertyKey_RealTime, sim, true);
            por(s, kVTCompressionPropertyKey_AllowFrameReordering, nao, true);
            por(s, kVTCompressionPropertyKey_ExpectedFrameRate, &CFNumber::new_i32(fps as i32), true);
            por(s, kVTCompressionPropertyKey_MaxKeyFrameInterval, &CFNumber::new_i32(fps as i32 * 2), true);
            por(s, kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, &CFNumber::new_f64(2.0), true);
            por(s, kVTCompressionPropertyKey_AverageBitRate, &CFNumber::new_i64(bitrate as i64), true);
            // Teto de bytes por segundo igual ao bitrate: o mais perto de CBR que o VideoToolbox dá em todo Mac.
            let limite = CFArray::from_retained_objects(&[CFNumber::new_i64(bitrate as i64 / 8), CFNumber::new_f64(1.0)]);
            por(s, kVTCompressionPropertyKey_DataRateLimits, &limite, true);
            let r = sessao.prepare_to_encode_frames();
            if r != 0 {
                return Err(format!("VTCompressionSessionPrepareToEncodeFrames: {r}"));
            }
        }

        let pendentes = Arc::new(AtomicUsize::new(0));
        let p = pendentes.clone();
        let params = Mutex::new(SpsPps::default());
        let saida: Saida = RcBlock::new(move |status: i32, _flags: VTEncodeInfoFlags, amostra: *mut CMSampleBuffer| {
            let _ = p.try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1));
            if status != 0 {
                eprintln!("VideoToolbox: erro {status} ao codificar");
                return;
            }
            let Some(amostra) = (unsafe { amostra.as_ref() }) else { return }; // quadro descartado
            match annexb(amostra) {
                Some((chave, ts_us, dados)) => {
                    let dados = params.lock().unwrap().completar(chave, dados);
                    laele_comum::pacote(chave, ts_us, &dados);
                }
                None => eprintln!("VideoToolbox: saída que não deu para ler"),
            }
        });
        Ok(Codificador { sessao, saida, pendentes, largura, altura, codec, nome })
    }

    /// Codificador ocupado (mais de 2 na fila, como `encodeQueueSize > 2`): o quadro fica de fora.
    pub fn ocupado(&self) -> bool {
        self.pendentes.load(Ordering::Acquire) > 2
    }

    /// Quadro do tamanho errado (captura no meio de uma troca) é ignorado.
    pub fn serve(&self, quadro: &CVPixelBuffer) -> bool {
        CVPixelBufferGetWidth(quadro) == self.largura as usize && CVPixelBufferGetHeight(quadro) == self.altura as usize
    }

    pub fn codificar(&self, quadro: &CVPixelBuffer, ts_us: i64, chave: bool) {
        let opcoes = chave.then(|| unsafe {
            CFDictionary::<CFString, CFType>::from_slices(&[kVTEncodeFrameOptionKey_ForceKeyFrame], &[CFBoolean::new(true)])
        });
        self.pendentes.fetch_add(1, Ordering::AcqRel);
        let r = unsafe {
            self.sessao.encode_frame_with_output_handler(
                quadro,
                CMTime::new(ts_us, 1_000_000),
                kCMTimeInvalid,
                opcoes.as_deref().map(|d| d.as_opaque()),
                null_mut(),
                RcBlock::as_ptr(&self.saida),
            )
        };
        if r != 0 {
            let _ = self.pendentes.try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1));
            eprintln!("VTCompressionSessionEncodeFrame: {r}");
        }
    }
}

impl Drop for Codificador {
    fn drop(&mut self) {
        // Termina o que está na fila (os pacotes saem antes do próximo "config") e solta o codificador.
        unsafe {
            self.sessao.complete_frames(kCMTimeInvalid);
            self.sessao.invalidate();
        }
    }
}

fn criar(largura: u32, altura: u32, baixa_latencia: bool) -> Result<CFRetained<VTCompressionSession>, String> {
    let sim: &CFType = CFBoolean::new(true);
    let especificacao = unsafe {
        let mut chaves = vec![kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder];
        if baixa_latencia {
            chaves.push(kVTVideoEncoderSpecification_EnableLowLatencyRateControl);
        }
        CFDictionary::<CFString, CFType>::from_slices(&chaves, &vec![sim; chaves.len()])
    };
    let mut sessao: *mut VTCompressionSession = null_mut();
    let r = unsafe {
        VTCompressionSession::create(
            None,
            largura as i32,
            altura as i32,
            kCMVideoCodecType_H264,
            Some(especificacao.as_opaque()),
            None,
            None,
            None, // a saída vai pelo bloco de encode_frame_with_output_handler
            null_mut(),
            NonNull::from(&mut sessao),
        )
    };
    match NonNull::new(sessao) {
        Some(s) if r == 0 => Ok(unsafe { CFRetained::from_raw(s) }),
        _ => Err(format!("VTCompressionSessionCreate {largura}x{altura}: {r}")),
    }
}

/// Uma propriedade da sessão; `avisar`: diz no log se o codificador recusar.
fn por(s: &CFType, chave: &CFString, valor: &CFType, avisar: bool) -> bool {
    let r = unsafe { VTSessionSetProperty(s, chave, Some(valor)) };
    if r != 0 && avisar {
        eprintln!("VideoToolbox recusou {chave}: {r}");
    }
    r == 0
}

/// (é quadro-chave, timestamp em µs, H.264 Annex B com SPS/PPS na frente se for chave)
fn annexb(amostra: &CMSampleBuffer) -> Option<(bool, f64, Vec<u8>)> {
    unsafe {
        let chave = !amostra
            .sample_attachments_array(false)
            .and_then(|a| CFRetained::cast_unchecked::<CFArray<CFDictionary<CFString, CFBoolean>>>(a).get(0))
            .and_then(|d| d.get(kCMSampleAttachmentKey_NotSync))
            .is_some_and(|b| b.as_bool());
        let t = amostra.presentation_time_stamp();
        let ts_us = if t.timescale > 0 { t.value as f64 * 1e6 / t.timescale as f64 } else { 0.0 };
        let formato = amostra.format_description()?;
        let (sps, tam) = parametro(&formato, 0)?;
        let params = if chave { vec![sps, parametro(&formato, 1)?.0] } else { vec![] };
        let bloco = amostra.data_buffer()?;
        let mut avcc = vec![0u8; bloco.data_length()];
        if bloco.copy_data_bytes(0, avcc.len(), NonNull::new(avcc.as_mut_ptr())?.cast()) != 0 {
            return None;
        }
        Some((chave, ts_us, h264::annexb(&params, &avcc, tam)?))
    }
}

/// SPS (0) ou PPS (1) do formato, e o tamanho do campo de tamanho das NALs no AVCC.
unsafe fn parametro(formato: &CMFormatDescription, i: usize) -> Option<(&[u8], usize)> {
    let (mut p, mut n, mut tam) = (null(), 0usize, 0i32);
    let r = CMVideoFormatDescriptionGetH264ParameterSetAtIndex(formato, i, &mut p, &mut n, null_mut(), &mut tam);
    (r == 0 && !p.is_null()).then(|| (std::slice::from_raw_parts(p, n), tam as usize))
}
