// H.264 por VA-API (Intel/AMD), com o libva aberto em tempo de execução: sem libva no PC, sem codificador H.264 por
// hardware (NVIDIA, máquina virtual) ou com qualquer falha, o ajudante responde "indisponivel" e o app fica no WebCodecs.
// BGRX->NV12 e a escala vão pela GPU (VPP); sem VPP, pela CPU (puro.rs). As structs são cópias de va.h,
// va_enc_h264.h e va_vpp.h (libva 2.x); os tamanhos estão conferidos no fim do arquivo.
// O driver escreve SPS/PPS e cabeçalhos de fatia sozinho (sem "packed headers"): menos chance de discordar dele.
#![allow(non_snake_case)]

use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::fs::File;
use std::os::fd::AsRawFd;
use std::ptr::null_mut;

type Dpy = *mut c_void;
type St = c_int;
type Id = c_uint;

const INVALIDO: Id = 0xffff_ffff;
const YUV420: u32 = 1;
const RC_CBR: u32 = 2;
const NV12: u32 = 0x3231_564E;
const PROGRESSIVO: c_int = 1;
const ENC_SLICE: c_int = 6;
const ENC_SLICE_LP: c_int = 8;
const ATR_RT_FORMAT: c_int = 0;
const ATR_RATE_CONTROL: c_int = 5;
const BUF_CODED: c_int = 21;
const BUF_SEQ: c_int = 22;
const BUF_PIC: c_int = 23;
const BUF_SLICE: c_int = 24;
const BUF_MISC: c_int = 27;
const MISC_FRAMERATE: u32 = 0;
const MISC_RATE_CONTROL: u32 = 1;
const MISC_HRD: u32 = 5;
const PIC_INVALIDA: u32 = 1;
const PIC_REF_CURTA: u32 = 8;
const PERFIL_NENHUM: c_int = -1;
const ENTRADA_VPP: c_int = 10;
const BUF_VPP: c_int = 41;
const RGB32: c_uint = 0x0002_0000;
const BGRX: u32 = 0x5852_4742;
const ATR_SUP_PIXEL_FORMAT: c_int = 1;
const ATR_SUP_SETTABLE: u32 = 2;
const VALOR_INTEIRO: c_int = 1;
const COR_BT709: c_int = 2;
const FAIXA_LIMITADA: u8 = 1;
const FAIXA_CHEIA: u8 = 2;

/// Perfis em ordem de preferência, com o nome do contrato.
const PERFIS: [(c_int, &str); 3] = [(7, "High"), (6, "Main"), (13, "Baseline")];

#[repr(C)]
#[derive(Clone, Copy)]
struct Atributo {
    tipo: c_int,
    valor: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Quadro {
    picture_id: Id,
    frame_idx: u32,
    flags: u32,
    top: i32,
    bottom: i32,
    reservado: [u32; 4],
}
const QUADRO_VAZIO: Quadro = Quadro { picture_id: INVALIDO, frame_idx: 0, flags: PIC_INVALIDA, top: 0, bottom: 0, reservado: [0; 4] };

#[repr(C)]
struct Seq {
    seq_parameter_set_id: u8,
    level_idc: u8,
    intra_period: u32,
    intra_idr_period: u32,
    ip_period: u32,
    bits_per_second: u32,
    max_num_ref_frames: u32,
    picture_width_in_mbs: u16,
    picture_height_in_mbs: u16,
    seq_fields: u32,
    bit_depth_luma_minus8: u8,
    bit_depth_chroma_minus8: u8,
    num_ref_frames_in_pic_order_cnt_cycle: u8,
    offset_for_non_ref_pic: i32,
    offset_for_top_to_bottom_field: i32,
    offset_for_ref_frame: [i32; 256],
    frame_cropping_flag: u8,
    frame_crop_left_offset: u32,
    frame_crop_right_offset: u32,
    frame_crop_top_offset: u32,
    frame_crop_bottom_offset: u32,
    vui_parameters_present_flag: u8,
    vui_fields: u32,
    aspect_ratio_idc: u8,
    sar_width: u32,
    sar_height: u32,
    num_units_in_tick: u32,
    time_scale: u32,
    reservado: [u32; 4],
}

#[repr(C)]
struct Pic {
    CurrPic: Quadro,
    ReferenceFrames: [Quadro; 16],
    coded_buf: Id,
    pic_parameter_set_id: u8,
    seq_parameter_set_id: u8,
    last_picture: u8,
    frame_num: u16,
    pic_init_qp: u8,
    num_ref_idx_l0_active_minus1: u8,
    num_ref_idx_l1_active_minus1: u8,
    chroma_qp_index_offset: i8,
    second_chroma_qp_index_offset: i8,
    pic_fields: u32,
    reservado: [u32; 4],
}

#[repr(C)]
struct Fatia {
    macroblock_address: u32,
    num_macroblocks: u32,
    macroblock_info: Id,
    slice_type: u8,
    pic_parameter_set_id: u8,
    idr_pic_id: u16,
    pic_order_cnt_lsb: u16,
    delta_pic_order_cnt_bottom: i32,
    delta_pic_order_cnt: [i32; 2],
    direct_spatial_mv_pred_flag: u8,
    num_ref_idx_active_override_flag: u8,
    num_ref_idx_l0_active_minus1: u8,
    num_ref_idx_l1_active_minus1: u8,
    RefPicList0: [Quadro; 32],
    RefPicList1: [Quadro; 32],
    luma_log2_weight_denom: u8,
    chroma_log2_weight_denom: u8,
    luma_weight_l0_flag: u8,
    luma_weight_l0: [i16; 32],
    luma_offset_l0: [i16; 32],
    chroma_weight_l0_flag: u8,
    chroma_weight_l0: [[i16; 2]; 32],
    chroma_offset_l0: [[i16; 2]; 32],
    luma_weight_l1_flag: u8,
    luma_weight_l1: [i16; 32],
    luma_offset_l1: [i16; 32],
    chroma_weight_l1_flag: u8,
    chroma_weight_l1: [[i16; 2]; 32],
    chroma_offset_l1: [[i16; 2]; 32],
    cabac_init_idc: u8,
    slice_qp_delta: i8,
    disable_deblocking_filter_idc: u8,
    slice_alpha_c0_offset_div2: i8,
    slice_beta_offset_div2: i8,
    reservado: [u32; 4],
}

#[repr(C)]
struct RateControl {
    bits_per_second: u32,
    target_percentage: u32,
    window_size: u32,
    initial_qp: u32,
    min_qp: u32,
    basic_unit_size: u32,
    rc_flags: u32,
    ICQ_quality_factor: u32,
    max_qp: u32,
    quality_factor: u32,
    target_frame_size: u32,
    reservado: [u32; 4],
}

#[repr(C)]
struct FrameRate {
    framerate: u32,
    flags: u32,
    reservado: [u32; 4],
}

#[repr(C)]
struct Hrd {
    initial_buffer_fullness: u32,
    buffer_size: u32,
    reservado: [u32; 4],
}

#[repr(C)]
struct Segmento {
    size: u32,
    bit_offset: u32,
    status: u32,
    reserved: u32,
    buf: *const u8,
    next: *const Segmento,
    reservado: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FormatoImagem {
    fourcc: u32,
    byte_order: u32,
    bits_per_pixel: u32,
    depth: u32,
    red_mask: u32,
    green_mask: u32,
    blue_mask: u32,
    alpha_mask: u32,
    reservado: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Imagem {
    image_id: Id,
    format: FormatoImagem,
    buf: Id,
    width: u16,
    height: u16,
    data_size: u32,
    num_planes: u32,
    pitches: [u32; 3],
    offsets: [u32; 3],
    num_palette_entries: i32,
    entry_bytes: i32,
    component_order: [i8; 4],
    reservado: [u32; 4],
}

#[repr(C)]
struct AtributoSuperficie {
    tipo: c_int,
    flags: u32,
    valor_tipo: c_int,
    valor: i64, // união de 8 bytes; o inteiro fica nos 4 primeiros (little-endian)
}

#[repr(C)]
struct Ret {
    x: i16,
    y: i16,
    w: u16,
    h: u16,
}

#[repr(C)]
struct ParamVpp {
    surface: Id,
    surface_region: *const Ret,
    surface_color_standard: c_int,
    output_region: *const Ret,
    output_background_color: u32,
    output_color_standard: c_int,
    pipeline_flags: u32,
    filter_flags: u32,
    filters: *mut Id,
    num_filters: u32,
    forward_references: *mut Id,
    num_forward_references: u32,
    backward_references: *mut Id,
    num_backward_references: u32,
    rotation_state: u32,
    blend_state: *const c_void,
    mirror_state: u32,
    additional_outputs: *mut Id,
    num_additional_outputs: u32,
    input_surface_flag: u32,
    output_surface_flag: u32,
    input_color_properties: [u8; 8], // chroma_sample_location, color_range, primaries, transfer, matrix, reservado
    output_color_properties: [u8; 8],
    processing_mode: c_int,
    output_hdr_metadata: *mut c_void,
    reservado: [u32; 16],
}

macro_rules! funcoes {
    ($($nome:ident: fn($($a:ty),*) -> $r:ty;)*) => {
        #[allow(non_snake_case)]
        struct Fns { $($nome: unsafe extern "C" fn($($a),*) -> $r,)* }
        impl Fns {
            unsafe fn carregar(lib: &libloading::Library) -> Result<Fns, libloading::Error> {
                Ok(Fns { $($nome: *lib.get(concat!(stringify!($nome), "\0").as_bytes())?,)* })
            }
        }
    };
}

funcoes! {
    vaInitialize: fn(Dpy, *mut c_int, *mut c_int) -> St;
    vaTerminate: fn(Dpy) -> St;
    vaErrorStr: fn(St) -> *const c_char;
    vaQueryVendorString: fn(Dpy) -> *const c_char;
    vaMaxNumEntrypoints: fn(Dpy) -> c_int;
    vaQueryConfigEntrypoints: fn(Dpy, c_int, *mut c_int, *mut c_int) -> St;
    vaGetConfigAttributes: fn(Dpy, c_int, c_int, *mut Atributo, c_int) -> St;
    vaCreateConfig: fn(Dpy, c_int, c_int, *mut Atributo, c_int, *mut Id) -> St;
    vaDestroyConfig: fn(Dpy, Id) -> St;
    vaCreateSurfaces: fn(Dpy, c_uint, c_uint, c_uint, *mut Id, c_uint, *mut c_void, c_uint) -> St;
    vaDestroySurfaces: fn(Dpy, *mut Id, c_int) -> St;
    vaCreateContext: fn(Dpy, Id, c_int, c_int, c_int, *mut Id, c_int, *mut Id) -> St;
    vaDestroyContext: fn(Dpy, Id) -> St;
    vaCreateBuffer: fn(Dpy, Id, c_int, c_uint, c_uint, *mut c_void, *mut Id) -> St;
    vaDestroyBuffer: fn(Dpy, Id) -> St;
    vaMapBuffer: fn(Dpy, Id, *mut *mut c_void) -> St;
    vaUnmapBuffer: fn(Dpy, Id) -> St;
    vaBeginPicture: fn(Dpy, Id, Id) -> St;
    vaRenderPicture: fn(Dpy, Id, *mut Id, c_int) -> St;
    vaEndPicture: fn(Dpy, Id) -> St;
    vaSyncSurface: fn(Dpy, Id) -> St;
    vaDeriveImage: fn(Dpy, Id, *mut Imagem) -> St;
    vaCreateImage: fn(Dpy, *mut FormatoImagem, c_int, c_int, *mut Imagem) -> St;
    vaPutImage: fn(Dpy, Id, Id, c_int, c_int, c_uint, c_uint, c_int, c_int, c_uint, c_uint) -> St;
    vaDestroyImage: fn(Dpy, Id) -> St;
}

/// O libva aberto num dispositivo que codifica H.264.
pub struct Va {
    f: Fns,
    dpy: Dpy,
    perfil: c_int,
    entrada: c_int,
    pub nome: String,
    _drm: File,
    _libs: (libloading::Library, libloading::Library),
}

impl Va {
    /// Procura um /dev/dri/renderD* com H.264 por hardware e CBR. Erro = motivo para o "indisponivel".
    pub fn abrir() -> Result<Va, String> {
        // SAFETY: bibliotecas do sistema; os símbolos têm a assinatura de va.h.
        let (va, drm) = unsafe { (libloading::Library::new("libva.so.2"), libloading::Library::new("libva-drm.so.2")) };
        let (va, drm) = match (va, drm) {
            (Ok(a), Ok(b)) => (a, b),
            _ => return Err("libva (VA-API) não está instalado".into()),
        };
        let f = unsafe { Fns::carregar(&va) }.map_err(|e| format!("libva antigo: {e}"))?;
        let get_display: unsafe extern "C" fn(c_int) -> Dpy =
            *unsafe { drm.get(b"vaGetDisplayDRM\0") }.map_err(|e| format!("libva-drm: {e}"))?;
        let mut motivo = "nenhuma placa de vídeo com VA-API".to_string();
        for n in 128..136 {
            let Ok(fd) = File::options().read(true).write(true).open(format!("/dev/dri/renderD{n}")) else { continue };
            let dpy = unsafe { get_display(fd.as_raw_fd()) };
            let (mut maior, mut menor) = (0, 0);
            if dpy.is_null() || unsafe { (f.vaInitialize)(dpy, &mut maior, &mut menor) } != 0 {
                continue;
            }
            let vendor = unsafe { CStr::from_ptr((f.vaQueryVendorString)(dpy)) }.to_string_lossy().into_owned();
            match unsafe { escolher_perfil(&f, dpy) } {
                Some((perfil, entrada, perfil_nome)) => {
                    let lp = if entrada == ENC_SLICE_LP { " LP" } else { "" };
                    let nome = format!("VA-API renderD{n} {perfil_nome}{lp} ({vendor})");
                    return Ok(Va { f, dpy, perfil, entrada, nome, _drm: fd, _libs: (va, drm) });
                }
                None => {
                    motivo = format!("a placa não codifica H.264 com CBR pelo VA-API ({vendor})");
                    unsafe { (f.vaTerminate)(dpy) };
                }
            }
        }
        Err(motivo)
    }

    fn checar(&self, st: St, o_que: &str) -> Result<(), String> {
        if st == 0 {
            return Ok(());
        }
        let msg = unsafe { CStr::from_ptr((self.f.vaErrorStr)(st)) }.to_string_lossy().into_owned();
        Err(format!("VA-API {o_que}: {msg} ({st})"))
    }
}

impl Drop for Va {
    fn drop(&mut self) {
        unsafe { (self.f.vaTerminate)(self.dpy) };
    }
}

unsafe fn escolher_perfil(f: &Fns, dpy: Dpy) -> Option<(c_int, c_int, &'static str)> {
    let mut lista = vec![0; (f.vaMaxNumEntrypoints)(dpy).max(1) as usize];
    for (perfil, nome) in PERFIS {
        let mut n = 0;
        if (f.vaQueryConfigEntrypoints)(dpy, perfil, lista.as_mut_ptr(), &mut n) != 0 {
            continue;
        }
        let tem = |e| lista[..n as usize].contains(&e);
        let entrada = if tem(ENC_SLICE) { ENC_SLICE } else if tem(ENC_SLICE_LP) { ENC_SLICE_LP } else { continue };
        let mut at = [Atributo { tipo: ATR_RT_FORMAT, valor: 0 }, Atributo { tipo: ATR_RATE_CONTROL, valor: 0 }];
        if (f.vaGetConfigAttributes)(dpy, perfil, entrada, at.as_mut_ptr(), 2) == 0 && at[0].valor & YUV420 != 0 && at[1].valor & RC_CBR != 0 {
            return Some((perfil, entrada, nome));
        }
    }
    None
}

/// Conversão BGRX->NV12 e escala na GPU (VA-API VPP): a CPU só copia a imagem capturada para a superfície.
struct Vpp {
    config: Id,
    contexto: Id,
    origem: Id,
    imagem: Option<(Imagem, bool)>,
    sw: u32,
    sh: u32,
}

/// Uma sessão de codificação de tamanho fixo (recriada a cada iniciar/trocar, como o goLive faz com o VideoEncoder).
pub struct Codificador<'a> {
    va: &'a Va,
    config: Id,
    contexto: Id,
    superficies: [Id; 3], // 0 = entrada, 1 e 2 = reconstruídas (referência e atual se revezam)
    saida: Id,
    imagem: Option<(Imagem, bool)>, // imagem NV12 da entrada (só no caminho da CPU) e se é derivada
    vpp: Option<Vpp>,
    w: u32,
    h: u32,
    fps: u32,
    bitrate: u32,
    quadro: u32,  // quadros desde o último IDR
    idr: u16,
    atual: usize, // qual das reconstruídas recebe este quadro
}

impl<'a> Codificador<'a> {
    pub fn new(va: &'a Va, w: u32, h: u32, fps: u32, bitrate: u32) -> Result<Self, String> {
        let f = &va.f;
        let (wa, ha) = ((w + 15) & !15, (h + 15) & !15);
        let mut c = Codificador {
            va,
            config: INVALIDO,
            contexto: INVALIDO,
            superficies: [INVALIDO; 3],
            saida: INVALIDO,
            imagem: None,
            vpp: None,
            w,
            h,
            fps,
            bitrate,
            quadro: 0,
            idr: 0,
            atual: 1,
        };
        unsafe {
            let mut at = [Atributo { tipo: ATR_RT_FORMAT, valor: YUV420 }, Atributo { tipo: ATR_RATE_CONTROL, valor: RC_CBR }];
            va.checar((f.vaCreateConfig)(va.dpy, va.perfil, va.entrada, at.as_mut_ptr(), 2, &mut c.config), "config")?;
            va.checar((f.vaCreateSurfaces)(va.dpy, YUV420, wa, ha, c.superficies.as_mut_ptr(), 3, null_mut(), 0), "superfícies")?;
            let (cw, ch) = (wa as c_int, ha as c_int);
            // Como o ffmpeg: o contexto do codificador recebe só as reconstruídas; a entrada vem de fora.
            let recons = c.superficies[1..].as_mut_ptr();
            va.checar((f.vaCreateContext)(va.dpy, c.config, cw, ch, PROGRESSIVO, recons, 2, &mut c.contexto), "contexto")?;
            va.checar((f.vaCreateBuffer)(va.dpy, c.contexto, BUF_CODED, wa * ha * 3 / 2 + 65536, 1, null_mut(), &mut c.saida), "saída")?;
            let mut vpp = Vpp { config: INVALIDO, contexto: INVALIDO, origem: INVALIDO, imagem: None, sw: 0, sh: 0 };
            let mut st = (f.vaCreateConfig)(va.dpy, PERFIL_NENHUM, ENTRADA_VPP, null_mut(), 0, &mut vpp.config);
            if st == 0 {
                st = (f.vaCreateContext)(va.dpy, vpp.config, cw, ch, PROGRESSIVO, c.superficies.as_mut_ptr(), 1, &mut vpp.contexto);
            }
            if st == 0 {
                c.vpp = Some(vpp);
            } else {
                eprintln!("laele-captura-linux: sem VPP ({}), convertendo na CPU", va.checar(st, "VPP").unwrap_err());
                c.soltar_vpp(vpp);
            }
        }
        Ok(c)
    }

    /// Escreve o próximo quadro (BGRX `sw`x`sh`, `passo` bytes por linha) na entrada do codificador, esticando para o
    /// tamanho dele (como o drawImage do renderer.js). Pela GPU; se o VPP falhar, segue pela CPU daí em diante.
    pub fn escrever_bgrx(&mut self, dados: &[u8], sw: usize, sh: usize, passo: usize) -> Result<(), String> {
        if self.vpp.is_some() {
            match self.pela_gpu(dados, sw, sh, passo) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    eprintln!("laele-captura-linux: {e}; convertendo na CPU");
                    let vpp = self.vpp.take().unwrap();
                    self.soltar_vpp(vpp);
                }
            }
        }
        self.pela_cpu(|nv| crate::puro::bgra_para_nv12(dados, sw, sh, passo, nv))
    }

    fn pela_gpu(&mut self, dados: &[u8], sw: usize, sh: usize, passo: usize) -> Result<(), String> {
        let (va, f) = (self.va, &self.va.f);
        let vpp = self.vpp.as_mut().unwrap();
        if (vpp.sw, vpp.sh) != (sw as u32, sh as u32) {
            // Fonte nova ou janela que mudou de tamanho: superfície de origem do tamanho dela.
            unsafe { soltar_superficie(va, &mut vpp.origem, &mut vpp.imagem) };
            vpp.sw = 0;
            let mut at = AtributoSuperficie { tipo: ATR_SUP_PIXEL_FORMAT, flags: ATR_SUP_SETTABLE, valor_tipo: VALOR_INTEIRO, valor: BGRX as i64 };
            let at_ptr = &mut at as *mut AtributoSuperficie as *mut c_void;
            let st = unsafe { (f.vaCreateSurfaces)(va.dpy, RGB32, sw as c_uint, sh as c_uint, &mut vpp.origem, 1, at_ptr, 1) };
            va.checar(st, "superfície BGRX")?;
            vpp.imagem = Some(unsafe { imagem_de(va, vpp.origem, BGRX, sw as u32, sh as u32) }?);
            (vpp.sw, vpp.sh) = (sw as u32, sh as u32);
        }
        let (im, derivada) = vpp.imagem.unwrap();
        unsafe {
            mapear(va, &im, |m| {
                let (p, o) = (im.pitches[0] as usize, im.offsets[0] as usize);
                if p < sw * 4 || o + p * (sh - 1) + sw * 4 > m.len() {
                    return Err("VA-API: imagem BGRX com layout inesperado".to_string());
                }
                for y in 0..sh {
                    m[o + y * p..o + y * p + sw * 4].copy_from_slice(&dados[y * passo..y * passo + sw * 4]);
                }
                Ok(())
            })?;
            if !derivada {
                let (w, h) = (sw as c_uint, sh as c_uint);
                va.checar((f.vaPutImage)(va.dpy, vpp.origem, im.image_id, 0, 0, w, h, 0, 0, w, h), "enviar imagem BGRX")?;
            }
            let origem = Ret { x: 0, y: 0, w: sw as u16, h: sh as u16 };
            let destino = Ret { x: 0, y: 0, w: self.w as u16, h: self.h as u16 };
            let mut pp: ParamVpp = std::mem::zeroed();
            pp.surface = vpp.origem;
            pp.surface_region = &origem;
            pp.output_region = &destino;
            pp.output_color_standard = COR_BT709;
            pp.input_color_properties[1] = FAIXA_CHEIA;
            pp.output_color_properties[1] = FAIXA_LIMITADA;
            let mut buf = INVALIDO;
            let ptr = &mut pp as *mut ParamVpp as *mut c_void;
            va.checar((f.vaCreateBuffer)(va.dpy, vpp.contexto, BUF_VPP, size_of::<ParamVpp>() as c_uint, 1, ptr, &mut buf), "VPP buffer")?;
            let r = va
                .checar((f.vaBeginPicture)(va.dpy, vpp.contexto, self.superficies[0]), "VPP início")
                .and_then(|_| va.checar((f.vaRenderPicture)(va.dpy, vpp.contexto, &mut buf, 1), "VPP"))
                .and_then(|_| va.checar((f.vaEndPicture)(va.dpy, vpp.contexto), "VPP fim"))
                .and_then(|_| va.checar((f.vaSyncSurface)(va.dpy, self.superficies[0]), "VPP esperar"));
            (f.vaDestroyBuffer)(va.dpy, buf);
            r
        }
    }

    /// Escreve o próximo quadro na superfície de entrada (NV12 do tamanho do codificador) pela CPU.
    fn pela_cpu(&mut self, preencher: impl FnOnce(&mut crate::puro::Nv12)) -> Result<(), String> {
        let (va, f) = (self.va, &self.va.f);
        if self.imagem.is_none() {
            self.imagem = Some(unsafe { imagem_de(va, self.superficies[0], NV12, (self.w + 15) & !15, (self.h + 15) & !15) }?);
        }
        let (im, derivada) = self.imagem.unwrap();
        let (h, w) = (self.h as usize, self.w as usize);
        unsafe {
            mapear(va, &im, |dados| {
                let (py, puv) = (im.pitches[0] as usize, im.pitches[1] as usize);
                let (oy, ouv) = (im.offsets[0] as usize, im.offsets[1] as usize);
                if oy + py * h > ouv || ouv + puv * (h / 2) > dados.len() || py < w || puv < w {
                    return Err("VA-API: imagem NV12 com layout inesperado".to_string());
                }
                let (a, b) = dados.split_at_mut(ouv);
                preencher(&mut crate::puro::Nv12 { y: &mut a[oy..oy + py * h], passo_y: py, uv: &mut b[..puv * (h / 2)], passo_uv: puv, w, h });
                Ok(())
            })?;
            if !derivada {
                let st = (f.vaPutImage)(va.dpy, self.superficies[0], im.image_id, 0, 0, self.w, self.h, 0, 0, self.w, self.h);
                va.checar(st, "enviar imagem")?;
            }
        }
        Ok(())
    }

    fn soltar_vpp(&self, mut v: Vpp) {
        let (d, f) = (self.va.dpy, &self.va.f);
        unsafe {
            soltar_superficie(self.va, &mut v.origem, &mut v.imagem);
            if v.contexto != INVALIDO {
                (f.vaDestroyContext)(d, v.contexto);
            }
            if v.config != INVALIDO {
                (f.vaDestroyConfig)(d, v.config);
            }
        }
    }

    /// Codifica o que está na superfície de entrada (o quadro novo ou o mesmo de antes) e devolve H.264 Annex B.
    pub fn codificar(&mut self, chave: bool) -> Result<Vec<u8>, String> {
        let (va, f) = (self.va, &self.va.f);
        if chave {
            self.quadro = 0;
            self.idr = self.idr.wrapping_add(1);
        }
        let (wmb, hmb) = ((self.w + 15) / 16, (self.h + 15) / 16);
        let high = va.perfil == 7;
        let cabac = va.perfil != 13;
        let poc = (2 * self.quadro) as i32;
        let atual = Quadro { picture_id: self.superficies[self.atual], frame_idx: self.quadro % 256, flags: 0, top: poc, bottom: poc, reservado: [0; 4] };
        let anterior = Quadro {
            picture_id: self.superficies[3 - self.atual],
            frame_idx: (self.quadro + 255) % 256,
            flags: PIC_REF_CURTA,
            top: poc - 2,
            bottom: poc - 2,
            reservado: [0; 4],
        };
        let mut buffers: Vec<Id> = Vec::with_capacity(6);
        let resultado = (|| unsafe {
            let mut criar = |tipo: c_int, tam: usize, dados: *const c_void| -> Result<(), String> {
                let mut id = INVALIDO;
                va.checar((f.vaCreateBuffer)(va.dpy, self.contexto, tipo, tam as c_uint, 1, dados as *mut c_void, &mut id), "buffer")?;
                buffers.push(id);
                Ok(())
            };
            if chave {
                let mut s: Seq = std::mem::zeroed();
                s.level_idc = 42;
                s.intra_period = self.fps * 2;
                s.intra_idr_period = self.fps * 2;
                s.ip_period = 1; // sem quadros B
                s.bits_per_second = self.bitrate;
                s.max_num_ref_frames = 1;
                s.picture_width_in_mbs = wmb as u16;
                s.picture_height_in_mbs = hmb as u16;
                // chroma 4:2:0, só quadros, direct_8x8, log2_max_frame_num = 8, POC tipo 2 (sem B, todos referência).
                s.seq_fields = 1 | 1 << 2 | 1 << 5 | 4 << 6 | 2 << 10;
                if wmb * 16 != self.w || hmb * 16 != self.h {
                    s.frame_cropping_flag = 1;
                    s.frame_crop_right_offset = (wmb * 16 - self.w) / 2;
                    s.frame_crop_bottom_offset = (hmb * 16 - self.h) / 2;
                }
                s.vui_parameters_present_flag = 1;
                // timing_info, bitstream_restriction, log2_max_mv_length 15/15, vetores além da borda.
                s.vui_fields = 1 << 1 | 1 << 2 | 15 << 3 | 15 << 8 | 1 << 15;
                s.num_units_in_tick = 1;
                s.time_scale = self.fps * 2;
                criar(BUF_SEQ, size_of::<Seq>(), &s as *const _ as _)?;
                criar_misc(&mut criar, MISC_RATE_CONTROL, RateControl {
                    bits_per_second: self.bitrate,
                    target_percentage: 100,
                    window_size: 1000,
                    initial_qp: 0,
                    min_qp: 0,
                    basic_unit_size: 0,
                    rc_flags: 0,
                    ICQ_quality_factor: 0,
                    max_qp: 0,
                    quality_factor: 0,
                    target_frame_size: 0,
                    reservado: [0; 4],
                })?;
                criar_misc(&mut criar, MISC_FRAMERATE, FrameRate { framerate: self.fps, flags: 0, reservado: [0; 4] })?;
                criar_misc(&mut criar, MISC_HRD, Hrd { initial_buffer_fullness: self.bitrate / 2, buffer_size: self.bitrate, reservado: [0; 4] })?;
            }
            let mut p: Pic = std::mem::zeroed();
            p.CurrPic = atual;
            p.ReferenceFrames = [QUADRO_VAZIO; 16];
            if !chave {
                p.ReferenceFrames[0] = anterior;
            }
            p.coded_buf = self.saida;
            p.frame_num = (self.quadro % 256) as u16; // log2_max_frame_num = 8
            p.pic_init_qp = 26;
            // idr, reference_pic_flag = 1, CABAC (Main/High), transform_8x8 (High), controle do deblocking.
            p.pic_fields = chave as u32 | 1 << 1 | (cabac as u32) << 3 | (high as u32) << 8 | 1 << 9;
            criar(BUF_PIC, size_of::<Pic>(), &p as *const _ as _)?;
            let mut s: Fatia = std::mem::zeroed();
            s.num_macroblocks = wmb * hmb;
            s.macroblock_info = INVALIDO;
            s.slice_type = if chave { 2 } else { 0 }; // I ou P
            s.idr_pic_id = self.idr;
            s.pic_order_cnt_lsb = poc as u16;
            s.RefPicList0 = [QUADRO_VAZIO; 32];
            s.RefPicList1 = [QUADRO_VAZIO; 32];
            if !chave {
                s.RefPicList0[0] = anterior;
            }
            criar(BUF_SLICE, size_of::<Fatia>(), &s as *const _ as _)?;

            va.checar((f.vaBeginPicture)(va.dpy, self.contexto, self.superficies[0]), "início do quadro")?;
            va.checar((f.vaRenderPicture)(va.dpy, self.contexto, buffers.as_mut_ptr(), buffers.len() as c_int), "parâmetros")?;
            va.checar((f.vaEndPicture)(va.dpy, self.contexto), "fim do quadro")?;
            va.checar((f.vaSyncSurface)(va.dpy, self.superficies[0]), "esperar codificação")?;
            let mut seg: *mut c_void = null_mut();
            va.checar((f.vaMapBuffer)(va.dpy, self.saida, &mut seg), "mapear saída")?;
            let mut out = Vec::new();
            let mut s = seg as *const Segmento;
            while !s.is_null() {
                let g = &*s;
                if !g.buf.is_null() {
                    out.extend_from_slice(std::slice::from_raw_parts(g.buf, g.size as usize));
                }
                s = g.next;
            }
            (f.vaUnmapBuffer)(va.dpy, self.saida);
            Ok(out)
        })();
        for b in buffers {
            unsafe { (f.vaDestroyBuffer)(va.dpy, b) };
        }
        self.quadro += 1;
        self.atual = 3 - self.atual;
        resultado
    }
}

unsafe fn criar_misc<T>(criar: &mut impl FnMut(c_int, usize, *const c_void) -> Result<(), String>, tipo: u32, v: T) -> Result<(), String> {
    // VAEncMiscParameterBuffer: o tipo (u32) seguido da struct.
    let mut b = vec![0u32; 1 + size_of::<T>().div_ceil(4)];
    b[0] = tipo;
    std::ptr::copy_nonoverlapping(&v as *const T as *const u8, b[1..].as_mut_ptr() as *mut u8, size_of::<T>());
    criar(BUF_MISC, 4 + size_of::<T>(), b.as_ptr() as _)
}

/// Imagem para escrever numa superfície: direto nela (vaDeriveImage) ou, onde o driver não deixa, à parte + vaPutImage.
unsafe fn imagem_de(va: &Va, sup: Id, fourcc: u32, w: u32, h: u32) -> Result<(Imagem, bool), String> {
    let f = &va.f;
    let mut im: Imagem = std::mem::zeroed();
    if (f.vaDeriveImage)(va.dpy, sup, &mut im) == 0 {
        if im.format.fourcc == fourcc {
            return Ok((im, true));
        }
        (f.vaDestroyImage)(va.dpy, im.image_id);
    }
    let mut fmt: FormatoImagem = std::mem::zeroed();
    fmt.fourcc = fourcc;
    if fourcc == BGRX {
        (fmt.byte_order, fmt.bits_per_pixel, fmt.depth) = (1, 32, 24);
        (fmt.red_mask, fmt.green_mask, fmt.blue_mask) = (0xff0000, 0xff00, 0xff);
    } else {
        fmt.bits_per_pixel = 12;
    }
    va.checar((f.vaCreateImage)(va.dpy, &mut fmt, w as c_int, h as c_int, &mut im), "imagem")?;
    Ok((im, false))
}

/// Mapeia o buffer da imagem enquanto `usar` escreve nele.
unsafe fn mapear(va: &Va, im: &Imagem, usar: impl FnOnce(&mut [u8]) -> Result<(), String>) -> Result<(), String> {
    let mut p: *mut c_void = null_mut();
    va.checar((va.f.vaMapBuffer)(va.dpy, im.buf, &mut p), "mapear imagem")?;
    // SAFETY: o driver garante data_size bytes mapeados.
    let r = usar(std::slice::from_raw_parts_mut(p as *mut u8, im.data_size as usize));
    (va.f.vaUnmapBuffer)(va.dpy, im.buf);
    r
}

unsafe fn soltar_superficie(va: &Va, sup: &mut Id, imagem: &mut Option<(Imagem, bool)>) {
    if let Some((im, _)) = imagem.take() {
        (va.f.vaDestroyImage)(va.dpy, im.image_id);
    }
    if *sup != INVALIDO {
        (va.f.vaDestroySurfaces)(va.dpy, sup, 1);
        *sup = INVALIDO;
    }
}

impl Drop for Codificador<'_> {
    fn drop(&mut self) {
        if let Some(v) = self.vpp.take() {
            self.soltar_vpp(v);
        }
        let (d, f) = (self.va.dpy, &self.va.f);
        unsafe {
            if let Some((im, _)) = self.imagem.take() {
                (f.vaDestroyImage)(d, im.image_id);
            }
            if self.saida != INVALIDO {
                (f.vaDestroyBuffer)(d, self.saida);
            }
            if self.contexto != INVALIDO {
                (f.vaDestroyContext)(d, self.contexto);
            }
            if self.superficies[0] != INVALIDO {
                (f.vaDestroySurfaces)(d, self.superficies.as_mut_ptr(), 3);
            }
            if self.config != INVALIDO {
                (f.vaDestroyConfig)(d, self.config);
            }
        }
    }
}

// Tamanhos e posições de va.h/va_enc_h264.h (libva 2.22, x86_64), medidos com gcc sobre os cabeçalhos oficiais;
// os valores dos campos de bits (seq_fields etc.) também foram conferidos lá.
const _: () = {
    use std::mem::offset_of;
    assert!(size_of::<Quadro>() == 36);
    assert!(size_of::<Seq>() == 1132 && offset_of!(Seq, seq_fields) == 28 && offset_of!(Seq, frame_cropping_flag) == 1068);
    assert!(offset_of!(Seq, vui_fields) == 1092 && offset_of!(Seq, time_scale) == 1112);
    assert!(size_of::<Pic>() == 648 && offset_of!(Pic, coded_buf) == 612 && offset_of!(Pic, frame_num) == 620 && offset_of!(Pic, pic_fields) == 628);
    assert!(size_of::<Fatia>() == 3140 && offset_of!(Fatia, RefPicList0) == 36 && offset_of!(Fatia, luma_weight_l0) == 2344);
    assert!(offset_of!(Fatia, chroma_weight_l1_flag) == 2860 && offset_of!(Fatia, cabac_init_idc) == 3118);
    assert!(size_of::<RateControl>() == 60 && size_of::<FrameRate>() == 24 && size_of::<Hrd>() == 24);
    assert!(size_of::<Segmento>() == 48 && offset_of!(Segmento, buf) == 16);
    assert!(size_of::<FormatoImagem>() == 48 && size_of::<Imagem>() == 120);
    assert!(size_of::<AtributoSuperficie>() == 24 && offset_of!(AtributoSuperficie, valor) == 16);
    assert!(size_of::<ParamVpp>() == 224 && offset_of!(ParamVpp, output_color_standard) == 36 && offset_of!(ParamVpp, filters) == 48);
    assert!(offset_of!(ParamVpp, blend_state) == 96 && offset_of!(ParamVpp, input_color_properties) == 132);
    assert!(offset_of!(ParamVpp, output_color_properties) == 140 && offset_of!(ParamVpp, output_hdr_metadata) == 152);
    assert!(offset_of!(Imagem, buf) == 52 && offset_of!(Imagem, pitches) == 68 && offset_of!(Imagem, offsets) == 80);
};
