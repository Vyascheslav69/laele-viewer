#![allow(non_upper_case_globals)] // os nomes dos eventos do Media Foundation
// Captura (duplicação do DXGI para telas, WGC para janelas) -> conversor (processador de vídeo do D3D11) -> codificador (MFT de hardware assíncrono), tudo na GPU.
// Uma thread só cuida de tudo: comandos, quadros da captura e eventos do codificador chegam pelo mesmo canal.
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use laele_comum::{self as comum, caber, Comando, Fonte, Opcoes, Ritmo, SpsPps};
use windows::core::{factory, IInspectable, Interface, BOOL, PWSTR};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureAccess, GraphicsCaptureAccessKind, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIKeyedMutex};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW};
use windows::Win32::Media::timeBeginPeriod;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

use crate::duplicacao::Duplicacao;
use crate::{encaixar_ponteiro, escolher_monitor, Monitor};

type Erro = Box<dyn std::error::Error>;

pub enum Aviso {
    Comando(Comando),
    // O número é a geração da captura ou do codificador: avisos de um que já foi trocado são ignorados.
    Quadro(u32),
    Reserva(u32), // a duplicação de tela parou de vez: seguir pelo WGC
    PedeEntrada(u32),
    TemSaida(u32),
}

// Os objetos COM do codificador assíncrono são de várias threads; o windows-rs não sabe disso.
pub struct Enviavel<T>(pub T);
unsafe impl<T> Send for Enviavel<T> {}

pub fn rodar() -> Result<(), Erro> {
    unsafe {
        // Retângulos dos monitores em pixels físicos (os limites do app vêm em DIP; escolher_monitor converte).
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        RoInitialize(RO_INIT_MULTITHREADED)?;
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        // Temporizador de 1 ms (o padrão é ~15,6 ms e o relógio de 16/33 ms sairia torto); o Chromium faz o mesmo com vídeo.
        timeBeginPeriod(1);
        let gpu = match Gpu::nova() {
            Ok(g) => g,
            Err(e) => comum::indisponivel(&format!("sem Direct3D 11 por hardware: {e}")),
        };
        let nome = match gpu.codificador() {
            Ok((_, nome)) => nome,
            Err(e) => comum::indisponivel(&format!("{e}")),
        };
        // Sem a moldura amarela: pede a permissão (o Windows pode negar; aí a moldura fica).
        if let Ok(op) = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless) {
            let _ = op.join();
        }
        eprintln!("codificador: {nome}");
        comum::pronto(&nome);

        let (tx, rx) = mpsc::channel();
        let tx_cmd = tx.clone();
        let comandos = comum::comandos();
        std::thread::spawn(move || {
            for c in comandos {
                if tx_cmd.send(Aviso::Comando(c)).is_err() {
                    break;
                }
            }
        });

        let mut t = Transmissao::new(gpu, tx);
        // Relógio em batidas fixas de `intervalo_ms` (como o setInterval do renderer.js), sem recomeçar a cada aviso.
        let mut batida = Instant::now();
        loop {
            let aviso = match rx.recv_timeout(batida.saturating_duration_since(Instant::now())) {
                Ok(a) => Some(a),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => unreachable!("a Transmissao guarda um Sender"),
            };
            match aviso {
                Some(Aviso::Comando(Comando::Iniciar(o))) => {
                    t.inicio = Instant::now();
                    t.trocar(o)?;
                }
                Some(Aviso::Comando(Comando::Trocar(o))) => t.trocar(o)?,
                Some(Aviso::Comando(Comando::Chave)) => t.ritmo.forcar_chave(),
                Some(Aviso::Comando(Comando::Parar)) => {
                    drop(t);
                    comum::fim();
                    return Ok(());
                }
                Some(Aviso::Quadro(g)) => t.quadro(g)?,
                Some(Aviso::Reserva(g)) => t.reserva(g),
                Some(Aviso::PedeEntrada(g)) => {
                    if let Some(c) = t.cod.as_mut().filter(|c| c.ger == g) {
                        c.pedidos += 1;
                    }
                }
                Some(Aviso::TemSaida(g)) => t.saida(g)?,
                None => {}
            }
            let relogio = Instant::now() >= batida;
            if relogio {
                batida += Duration::from_secs_f64(t.ritmo.intervalo_ms() / 1000.0);
                batida = batida.max(Instant::now());
            }
            t.enviar(relogio)?;
        }
    }
}

/* ---------- Direct3D 11 (um device para captura, conversão e codificador) ---------- */

struct Gpu {
    device: ID3D11Device,
    video: ID3D11VideoDevice,
    video_ctx: ID3D11VideoContext,
    d3d: IDirect3DDevice,
    gerente: IMFDXGIDeviceManager,
    luid: [u8; 8],
}

impl Gpu {
    unsafe fn nova() -> Result<Gpu, Erro> {
        let mut device = None;
        let mut contexto = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut contexto),
        )?;
        let device: ID3D11Device = device.ok_or("sem device")?;
        let contexto: ID3D11DeviceContext = contexto.ok_or("sem contexto")?;
        let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true); // o Media Foundation usa o mesmo device
        let dxgi = device.cast::<IDXGIDevice>()?;
        let l = dxgi.GetAdapter()?.GetDesc()?.AdapterLuid;
        let mut luid = [0u8; 8];
        luid[..4].copy_from_slice(&l.LowPart.to_le_bytes());
        luid[4..].copy_from_slice(&l.HighPart.to_le_bytes());
        let mut token = 0;
        let mut gerente = None;
        MFCreateDXGIDeviceManager(&mut token, &mut gerente)?;
        let gerente = gerente.ok_or("sem gerente DXGI")?;
        gerente.ResetDevice(&device, token)?;
        Ok(Gpu {
            video: device.cast()?,
            video_ctx: contexto.cast()?,
            d3d: CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?,
            device,
            gerente,
            luid,
        })
    }

    unsafe fn enumerador(&self, entrada: (u32, u32), saida: (u32, u32), fps: u32) -> Result<ID3D11VideoProcessorEnumerator, Erro> {
        Ok(self.video.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL { Numerator: fps, Denominator: 1 },
            InputWidth: entrada.0,
            InputHeight: entrada.1,
            OutputFrameRate: DXGI_RATIONAL { Numerator: fps, Denominator: 1 },
            OutputWidth: saida.0,
            OutputHeight: saida.1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        })?)
    }

    /// O conversor desta placa aceita duas imagens de uma vez, com transparência (a tela e o ponteiro por cima)?
    unsafe fn desenha_ponteiro(&self) -> Result<(), Erro> {
        let mut caps = D3D11_VIDEO_PROCESSOR_CAPS::default();
        self.enumerador((1920, 1080), (1920, 1080), 60)?.GetVideoProcessorCaps(&mut caps)?;
        if caps.MaxInputStreams < 2 || caps.FeatureCaps & D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ALPHA_STREAM.0 as u32 == 0 {
            return Err("a placa de vídeo não desenha o ponteiro no vídeo".into());
        }
        Ok(())
    }

    /// O primeiro codificador H.264 de hardware da mesma placa do device (notebook com duas placas: a certa).
    unsafe fn codificador(&self) -> Result<(IMFActivate, String), Erro> {
        let mut atributos = None;
        MFCreateAttributes(&mut atributos, 1)?;
        let atributos = atributos.ok_or("sem atributos")?;
        atributos.SetBlob(&MFT_ENUM_ADAPTER_LUID, &self.luid)?;
        let mut lista: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut quantos = 0u32;
        MFTEnum2(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 }),
            Some(&MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 }),
            &atributos,
            &mut lista,
            &mut quantos,
        )?;
        let primeiro = (quantos > 0).then(|| (*lista).clone()).flatten();
        for i in 0..quantos as usize {
            std::ptr::drop_in_place(lista.add(i));
        }
        CoTaskMemFree(Some(lista as _));
        let ativador = primeiro.ok_or("nenhum codificador H.264 por hardware nesta placa de vídeo")?;
        let mut nome = PWSTR::null();
        let mut n = 0;
        let texto = if ativador.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut nome, &mut n).is_ok() {
            let s = nome.to_string().unwrap_or_default();
            CoTaskMemFree(Some(nome.0 as _));
            s
        } else {
            "H.264 por hardware".into()
        };
        Ok((ativador, texto))
    }
}

/* ---------- captura (duplicação do DXGI ou Windows.Graphics.Capture) ---------- */

struct Captura {
    via: Via,
    tamanho: SizeInt32,
    ger: u32,
    origem: Origem,
    sumiu: bool,
}

enum Via {
    Dxgi(Duplicacao),
    Wgc { pool: Direct3D11CaptureFramePool, sessao: GraphicsCaptureSession, _item: GraphicsCaptureItem },
}

#[derive(Clone, Copy, PartialEq)]
enum Origem {
    Janela(HWND),
    Monitor(HMONITOR),
}

impl Origem {
    unsafe fn achar(fonte: &Fonte) -> Result<Origem, Erro> {
        let origem = if fonte.e_janela() {
            Origem::Janela(HWND(fonte.numero().unwrap_or(0) as usize as _))
        } else {
            let monitores = monitores();
            // Acesso remoto: a tela virtual pelo nome; senão pelos limites que o app mandou.
            let pelo_nome = fonte.monitor.as_ref().and_then(|n| monitores.iter().position(|m| m.2.eq_ignore_ascii_case(n)));
            let i = pelo_nome.unwrap_or_else(|| escolher_monitor(&monitores.iter().map(|m| m.1.clone()).collect::<Vec<_>>(), fonte.limites.as_ref()));
            Origem::Monitor(monitores.get(i).ok_or("nenhum monitor")?.0)
        };
        if !origem.existe() {
            return Err(format!("{} não existe mais", fonte.id).into());
        }
        Ok(origem)
    }

    unsafe fn existe(&self) -> bool {
        match *self {
            Origem::Janela(h) => IsWindow(Some(h)).as_bool(),
            Origem::Monitor(h) => GetMonitorInfoW(h, &mut MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() }).as_bool(),
        }
    }
}

impl Captura {
    /// Tela: duplicação do DXGI, para o mouse de quem joga em tela cheia não sumir (duplicacao.rs); WGC se não der.
    /// O acesso remoto (`fonte.monitor`) fica no WGC: só ele garante a imagem sem o ponteiro numa tela virtual.
    unsafe fn abrir(gpu: &Gpu, origem: Origem, o: &Opcoes, ger: u32, tx: &Sender<Aviso>) -> Result<Captura, Erro> {
        if let (Origem::Monitor(h), true, None) = (origem, o.cursor, &o.fonte.monitor) {
            let aberta = gpu.desenha_ponteiro().and_then(|_| Ok(Duplicacao::abrir(&gpu.device, h, ger, tx)?));
            match aberta {
                Ok((d, (w, h))) => {
                    eprintln!("captura: duplicação de tela (DXGI)");
                    let tamanho = SizeInt32 { Width: w as i32, Height: h as i32 };
                    return Ok(Captura { via: Via::Dxgi(d), tamanho, ger, origem, sumiu: false });
                }
                Err(e) => eprintln!("captura: WGC, sem a duplicação de tela ({e}); o mouse pode sumir em jogos em tela cheia"),
            }
        }
        Captura::wgc(gpu, origem, o.cursor, ger, tx)
    }

    unsafe fn wgc(gpu: &Gpu, origem: Origem, cursor: bool, ger: u32, tx: &Sender<Aviso>) -> Result<Captura, Erro> {
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = match origem {
            Origem::Janela(h) => interop.CreateForWindow(h)?,
            Origem::Monitor(h) => interop.CreateForMonitor(h)?,
        };
        let tamanho = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&gpu.d3d, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, tamanho)?;
        let sessao = pool.CreateCaptureSession(&item)?;
        let _ = sessao.SetIsBorderRequired(false);
        let _ = sessao.SetIsCursorCaptureEnabled(cursor);
        // Até 120 quadros/s da captura: limitar ao fps somaria até um intervalo de espera ao atraso (medido no spike).
        let _ = sessao.SetMinUpdateInterval(TimeSpan { Duration: 10_000_000 / 120 });
        let txq = tx.clone();
        pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |_, _| {
            let _ = txq.send(Aviso::Quadro(ger));
            Ok(())
        }))?;
        sessao.StartCapture()?;
        Ok(Captura { via: Via::Wgc { pool, sessao, _item: item }, tamanho, ger, origem, sumiu: false })
    }
}

impl Drop for Captura {
    fn drop(&mut self) {
        if let Via::Wgc { pool, sessao, .. } = &self.via {
            let _ = sessao.Close();
            let _ = pool.Close();
        }
    }
}

/// Monitores: identificador, retângulo/escala e nome no Windows ("\\\\.\\DISPLAY1").
unsafe fn monitores() -> Vec<(HMONITOR, Monitor, String)> {
    unsafe extern "system" fn um(h: HMONITOR, _: HDC, _: *mut RECT, dados: LPARAM) -> BOOL {
        let lista = &mut *(dados.0 as *mut Vec<(HMONITOR, Monitor, String)>);
        let mut ex = MONITORINFOEXW::default();
        ex.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(h, &mut ex as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool() {
            let info = ex.monitorInfo;
            let r = info.rcMonitor;
            let (mut dx, mut dy) = (96, 96);
            let _ = GetDpiForMonitor(h, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let m = Monitor { rect: [r.left, r.top, r.right - r.left, r.bottom - r.top], escala: dx as f64 / 96.0, principal: info.dwFlags & 1 != 0 };
            let fim = ex.szDevice.iter().position(|&c| c == 0).unwrap_or(ex.szDevice.len());
            lista.push((h, m, String::from_utf16_lossy(&ex.szDevice[..fim])));
        }
        true.into()
    }
    let mut lista: Vec<(HMONITOR, Monitor, String)> = Vec::new();
    let _ = EnumDisplayMonitors(None, None, Some(um), LPARAM(&mut lista as *mut _ as isize));
    lista
}

/* ---------- conversor BGRA -> NV12 (e escala) na GPU ---------- */

struct Conversor {
    enumerador: ID3D11VideoProcessorEnumerator,
    processador: ID3D11VideoProcessor,
    entrada: (u32, u32),
    saida: (u32, u32),
    saidas: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>, // anel: o codificador pode segurar uma enquanto trabalha
    anel: usize,
}

impl Conversor {
    unsafe fn novo(gpu: &Gpu, entrada: (u32, u32), saida: (u32, u32), fps: u32) -> Result<Conversor, Erro> {
        let enumerador = gpu.enumerador(entrada, saida, fps)?;
        let processador = gpu.video.CreateVideoProcessor(&enumerador, 0)?;
        // Entrada RGB 0-255; saída BT.709 16-235 (bits: YCbCr_Matrix = 709, Nominal_Range = 16-235).
        gpu.video_ctx.VideoProcessorSetStreamColorSpace(&processador, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 });
        gpu.video_ctx.VideoProcessorSetOutputColorSpace(&processador, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0b01_0100 });
        gpu.video_ctx.VideoProcessorSetStreamAutoProcessingMode(&processador, 0, false);
        let mut saidas = Vec::new();
        for _ in 0..6 {
            let mut tex = None;
            gpu.device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: saida.0,
                    Height: saida.1,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_NV12,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32,
                    ..Default::default()
                },
                None,
                Some(&mut tex),
            )?;
            let tex: ID3D11Texture2D = tex.ok_or("sem textura")?;
            let mut vista = None;
            gpu.video.CreateVideoProcessorOutputView(
                &tex,
                &enumerador,
                &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, ..Default::default() },
                Some(&mut vista),
            )?;
            saidas.push((tex, vista.ok_or("sem vista")?));
        }
        Ok(Conversor { enumerador, processador, entrada, saida, saidas, anel: 0 })
    }

    unsafe fn vista(&self, gpu: &Gpu, textura: &ID3D11Texture2D) -> Result<Option<ID3D11VideoProcessorInputView>, Erro> {
        let mut vista = None;
        gpu.video.CreateVideoProcessorInputView(
            textura,
            &self.enumerador,
            &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() },
            Some(&mut vista),
        )?;
        Ok(vista)
    }

    /// Converte o quadro da captura (só a parte `conteudo`, a textura pode ser maior) numa textura NV12 do anel, com o
    /// `ponteiro` (desenho e posição na tela) por cima, se vier.
    unsafe fn converter(&mut self, gpu: &Gpu, textura: &ID3D11Texture2D, conteudo: SizeInt32, ponteiro: Option<(&ID3D11Texture2D, i32, i32)>) -> Result<ID3D11Texture2D, Erro> {
        let recorte = RECT {
            left: 0,
            top: 0,
            right: conteudo.Width.clamp(1, self.entrada.0 as i32),
            bottom: conteudo.Height.clamp(1, self.entrada.1 as i32),
        };
        gpu.video_ctx.VideoProcessorSetStreamSourceRect(&self.processador, 0, true, Some(&recorte));
        let mut vistas = vec![self.vista(gpu, textura)?];
        if let Some((desenho, x, y)) = ponteiro {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            desenho.GetDesc(&mut d);
            if let Some((parte, lugar)) = encaixar_ponteiro((x, y), (d.Width, d.Height), self.entrada, self.saida) {
                let r = |[left, top, right, bottom]: [i32; 4]| RECT { left, top, right, bottom };
                let ctx = &gpu.video_ctx;
                ctx.VideoProcessorSetStreamColorSpace(&self.processador, 1, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 });
                ctx.VideoProcessorSetStreamAutoProcessingMode(&self.processador, 1, false);
                ctx.VideoProcessorSetStreamAlpha(&self.processador, 1, true, 1.0); // sem isso o alfa do desenho é ignorado (quadrado preto)
                ctx.VideoProcessorSetStreamSourceRect(&self.processador, 1, true, Some(&r(parte)));
                ctx.VideoProcessorSetStreamDestRect(&self.processador, 1, true, Some(&r(lugar)));
                vistas.push(self.vista(gpu, desenho)?);
            }
        }
        let (tex, vista_saida) = &self.saidas[self.anel];
        self.anel = (self.anel + 1) % self.saidas.len();
        let fluxos: Vec<_> = vistas
            .into_iter()
            .map(|v| D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: std::mem::ManuallyDrop::new(v), ..Default::default() })
            .collect();
        let r = gpu.video_ctx.VideoProcessorBlt(&self.processador, vista_saida, 0, &fluxos);
        for f in fluxos {
            drop(std::mem::ManuallyDrop::into_inner(f.pInputSurface));
        }
        r?;
        Ok(tex.clone())
    }
}

/* ---------- codificador H.264 por hardware (Media Foundation, assíncrono) ---------- */

struct Codificador {
    ativador: IMFActivate,
    mft: IMFTransform,
    codec: ICodecAPI,
    fornece: bool,
    pedidos: u32,
    ger: u32,
    tamanho: (u32, u32),
    fps: u32,
    perfil: &'static str,
}

const PERFIS: [(eAVEncH264VProfile, &str); 3] = [
    (eAVEncH264VProfile_High, "avc1.64002A"),
    (eAVEncH264VProfile_Main, "avc1.4D402A"),
    (eAVEncH264VProfile_Base, "avc1.42E02A"),
];

impl Codificador {
    unsafe fn novo(gpu: &Gpu, (w, h): (u32, u32), fps_pedido: u32, bitrate: u32, ger: u32, tx: &Sender<Aviso>) -> Result<Codificador, Erro> {
        let (ativador, _) = gpu.codificador()?;
        let mft: IMFTransform = ativador.ActivateObject()?;
        mft.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
        mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, gpu.gerente.as_raw() as usize)?;
        let codec: ICodecAPI = mft.cast()?;
        codec.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true))?;
        let _ = codec.SetValue(&CODECAPI_AVEncCommonRateControlMode, &VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32));
        let _ = codec.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bitrate));
        let _ = codec.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &VARIANT::from(0u32));

        let tipo = |sub: windows::core::GUID, fps: u32| -> Result<IMFMediaType, Erro> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &sub)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, (w as u64) << 32 | h as u64)?;
            t.SetUINT64(&MF_MT_FRAME_RATE, (fps as u64) << 32 | 1)?;
            t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, 1 << 32 | 1)?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            Ok(t)
        };
        // Perfil High, senão Main, senão Baseline; 60 fps, senão 30.
        let mut escolha = None;
        'busca: for fps in if fps_pedido > 30 { vec![fps_pedido, 30] } else { vec![fps_pedido] } {
            for (perfil, nome) in PERFIS {
                let saida = tipo(MFVideoFormat_H264, fps)?;
                saida.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
                saida.SetUINT32(&MF_MT_MPEG2_PROFILE, perfil.0 as u32)?;
                if mft.SetOutputType(0, &saida, 0).is_err() {
                    continue;
                }
                let entrada = tipo(MFVideoFormat_NV12, fps)?;
                entrada.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
                entrada.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
                if mft.SetInputType(0, &entrada, 0).is_ok() {
                    escolha = Some((fps, nome));
                    break 'busca;
                }
            }
        }
        let Some((fps, perfil)) = escolha else {
            let _ = ativador.ShutdownObject();
            return Err(format!("o codificador recusou {w}x{h} {fps_pedido} fps em todos os perfis").into());
        };
        // Quadro-chave é o Ritmo quem pede (a cada 2 s); o GOP do codificador fica bem maior para não somar.
        let _ = codec.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(fps * 10));
        let fornece = mft.GetOutputStreamInfo(0)?.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;

        // Eventos (pede entrada / tem saída) numa thread à parte; acaba quando o codificador é desligado (Drop).
        let eventos = Enviavel(mft.cast::<IMFMediaEventGenerator>()?);
        let tx = tx.clone();
        std::thread::spawn(move || {
            let eventos = eventos;
            while let Ok(ev) = eventos.0.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)) {
                let aviso = match MF_EVENT_TYPE(ev.GetType().unwrap_or(0) as i32) {
                    METransformNeedInput => Aviso::PedeEntrada(ger),
                    METransformHaveOutput => Aviso::TemSaida(ger),
                    _ => continue,
                };
                if tx.send(aviso).is_err() {
                    break;
                }
            }
        });
        Ok(Codificador { ativador, mft, codec, fornece, pedidos: 0, ger, tamanho: (w, h), fps, perfil })
    }

    unsafe fn codificar(&mut self, nv12: &ID3D11Texture2D, agora_ms: f64, intervalo_ms: f64, chave: bool) -> Result<(), Erro> {
        let amostra = MFCreateSample()?;
        amostra.AddBuffer(&MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, nv12, 0, false)?)?;
        amostra.SetSampleTime((agora_ms * 10_000.0) as i64)?;
        amostra.SetSampleDuration((intervalo_ms * 10_000.0) as i64)?;
        if chave {
            self.codec.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32))?;
        }
        self.mft.ProcessInput(0, &amostra, 0)?;
        self.pedidos -= 1;
        Ok(())
    }

    /// Tira um quadro codificado: (quadro-chave?, µs, H.264 Annex B).
    unsafe fn tirar(&mut self) -> Result<Option<(bool, f64, Vec<u8>)>, Erro> {
        let info = self.mft.GetOutputStreamInfo(0)?;
        let mut buf = MFT_OUTPUT_DATA_BUFFER::default();
        if !self.fornece {
            let a = MFCreateSample()?;
            a.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(1 << 20))?)?;
            buf.pSample = std::mem::ManuallyDrop::new(Some(a));
        }
        let mut status = 0;
        let r = self.mft.ProcessOutput(0, std::slice::from_mut(&mut buf), &mut status);
        let amostra = std::mem::ManuallyDrop::into_inner(buf.pSample);
        drop(std::mem::ManuallyDrop::into_inner(buf.pEvents));
        match r {
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                self.mft.SetOutputType(0, &self.mft.GetOutputAvailableType(0, 0)?, 0)?;
                return Ok(None);
            }
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
            Err(e) => return Err(e.into()),
            Ok(()) => {}
        }
        let Some(amostra) = amostra else { return Ok(None) };
        let chave = amostra.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
        let tempo_us = amostra.GetSampleTime()? as f64 / 10.0;
        let buffer = amostra.ConvertToContiguousBuffer()?;
        let mut p = std::ptr::null_mut();
        let mut len = 0u32;
        buffer.Lock(&mut p, None, Some(&mut len))?;
        let dados = std::slice::from_raw_parts(p, len as usize).to_vec();
        buffer.Unlock()?;
        Ok(Some((chave, tempo_us, dados)))
    }
}

impl Drop for Codificador {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            if let Ok(s) = self.mft.cast::<IMFShutdown>() {
                let _ = s.Shutdown(); // solta a thread de eventos (GetEvent devolve MF_E_SHUTDOWN)
            }
            let _ = self.ativador.ShutdownObject();
        }
    }
}

/* ---------- a transmissão: junta as peças no ritmo do renderer.js ---------- */

struct Transmissao {
    gpu: Gpu,
    tx: Sender<Aviso>,
    ger: u32,
    captura: Option<Captura>,
    conversor: Option<Conversor>,
    cod: Option<Codificador>,
    ritmo: Ritmo,
    ultimo: Option<ID3D11Texture2D>, // último quadro em NV12, para repetir com a tela parada
    novo: bool,                      // `ultimo` ainda não foi para o codificador
    sps: SpsPps,
    inicio: Instant,
}

impl Transmissao {
    fn new(gpu: Gpu, tx: Sender<Aviso>) -> Transmissao {
        Transmissao {
            gpu,
            tx,
            ger: 0,
            captura: None,
            conversor: None,
            cod: None,
            ritmo: Ritmo::new(30),
            ultimo: None,
            novo: false,
            sps: SpsPps::default(),
            inicio: Instant::now(),
        }
    }

    fn agora(&self) -> f64 {
        self.inicio.elapsed().as_secs_f64() * 1000.0
    }

    /// iniciar/trocar: fonte nova (se mudou) e codificação nova; manda "config" e recomeça com quadro-chave.
    /// Fonte que não abre: erro não fatal e tudo continua como estava.
    unsafe fn trocar(&mut self, o: Opcoes) -> Result<(), Erro> {
        self.ger += 1;
        // Sempre abre a captura de novo: o item novo manda logo um quadro, mesmo com a tela parada.
        let aberta = Origem::achar(&o.fonte).and_then(|origem| {
            // A mesma tela já duplicada: fecha antes, o Windows só aceita uma duplicação dela por processo.
            if self.captura.as_ref().is_some_and(|c| c.origem == origem && matches!(c.via, Via::Dxgi(_))) {
                self.captura = None;
            }
            Captura::abrir(&self.gpu, origem, &o, self.ger, &self.tx)
        });
        match aberta {
            Ok(c) => self.captura = Some(c),
            Err(e) => {
                comum::erro(&format!("não deu para capturar {}: {e}", o.fonte.id), false);
                return Ok(());
            }
        };
        let tamanho = self.captura.as_ref().unwrap().tamanho;
        let entrada = (tamanho.Width as u32, tamanho.Height as u32);
        let saida = caber(entrada.0, entrada.1, o.res);
        self.cod = None; // desliga o antigo antes de abrir outro (alguns codificadores só abrem uma sessão por vez)
        let cod = Codificador::novo(&self.gpu, saida, o.fps, o.bitrate, self.ger, &self.tx)?;
        self.conversor = None;
        eprintln!("transmitindo: {} {}x{} -> {}x{} {} fps, {}, {} Mbps", o.fonte.id, entrada.0, entrada.1, saida.0, saida.1, cod.fps, cod.perfil, o.bitrate as f64 / 1e6);
        comum::config(cod.perfil, saida.0, saida.1, cod.fps);
        self.ritmo = Ritmo::new(cod.fps);
        self.cod = Some(cod);
        self.ultimo = None;
        self.novo = false;
        self.sps = SpsPps::default();
        Ok(())
    }

    /// A duplicação de tela não voltou: a mesma tela pelo WGC, com o codificador e a transmissão como estão.
    unsafe fn reserva(&mut self, ger: u32) {
        let Some(origem) = self.captura.as_ref().filter(|c| c.ger == ger).map(|c| c.origem) else { return };
        eprintln!("captura: a duplicação de tela não voltou, seguindo pelo WGC");
        match Captura::wgc(&self.gpu, origem, true, ger, &self.tx) {
            Ok(c) => self.captura = Some(c),
            Err(e) => comum::erro(&format!("a captura da tela parou: {e}"), false),
        }
    }

    /// Quadro novo da captura: converte para NV12 já (o WGC só manda quadro quando a imagem muda, e o codificador
    /// pode ainda não ter pedido entrada) e manda para o codificador se o ritmo deixa.
    unsafe fn quadro(&mut self, ger: u32) -> Result<(), Erro> {
        let Some(cap) = self.captura.as_mut().filter(|c| c.ger == ger) else { return Ok(()) };
        let Some(cod) = self.cod.as_ref() else { return Ok(()) };
        // `q` (WGC) ou a trava (DXGI) seguram a textura até a conversão acabar.
        let (textura, conteudo, tela, q) = match &cap.via {
            Via::Dxgi(d) => {
                let tela = d.tela();
                let Some(textura) = tela.textura.clone() else { return Ok(()) };
                (textura, None, Some(tela), None)
            }
            Via::Wgc { pool, .. } => {
                let mut ultimo = None;
                while let Ok(q) = pool.TryGetNextFrame() {
                    ultimo = Some(q);
                }
                let Some(q) = ultimo else { return Ok(()) };
                (q.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?, Some(q.ContentSize()?), None, Some(q))
            }
        };
        let mut d = D3D11_TEXTURE2D_DESC::default();
        textura.GetDesc(&mut d);
        let conteudo = conteudo.unwrap_or(SizeInt32 { Width: d.Width as i32, Height: d.Height as i32 });
        if self.conversor.as_ref().map(|c| c.entrada) != Some((d.Width, d.Height)) {
            self.conversor = Some(Conversor::novo(&self.gpu, (d.Width, d.Height), cod.tamanho, cod.fps)?);
        }
        let conversor = self.conversor.as_mut().unwrap();
        let nv12 = match &tela {
            None => conversor.converter(&self.gpu, &textura, conteudo, None),
            Some(t) => {
                let ponteiro = t.ponteiro.as_ref().filter(|_| t.visivel).map(|p| (p, t.x, t.y));
                let trava = textura.cast::<IDXGIKeyedMutex>()?;
                trava.AcquireSync(0, u32::MAX)?;
                let r = conversor.converter(&self.gpu, &textura, conteudo, ponteiro);
                trava.ReleaseSync(0)?;
                r
            }
        };
        self.ultimo = Some(nv12?);
        self.novo = true;
        drop(q);
        if conteudo != cap.tamanho {
            // Janela ou tela mudou de tamanho: pool do tamanho novo; a saída fica igual, reescalada (como o WebCodecs).
            if let Via::Wgc { pool, .. } = &cap.via {
                pool.Recreate(&self.gpu.d3d, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, conteudo)?;
            }
            cap.tamanho = conteudo;
        }
        self.enviar(false)
    }

    /// Chamado depois de cada aviso e a cada batida do relógio: quadro novo vai se o ritmo aceita; tela parada (ou fonte fechada)
    /// repete o último. Codificador sem pedido de entrada: espera (o quadro novo continua guardado).
    unsafe fn enviar(&mut self, relogio: bool) -> Result<(), Erro> {
        // Janela fechada ou monitor desligado: avisa uma vez e segue repetindo o último quadro; o app decide.
        // (O evento Closed do WGC precisa de uma DispatcherQueue nesta thread; olhar a cada batida é mais simples.)
        if let Some(cap) = self.captura.as_mut().filter(|c| relogio && !c.sumiu && !c.origem.existe()) {
            cap.sumiu = true;
            comum::erro("a fonte foi fechada; repetindo o último quadro", false);
        }
        let agora = self.agora();
        let (Some(cod), Some(nv12)) = (self.cod.as_mut(), self.ultimo.as_ref()) else { return Ok(()) };
        let vai = if self.novo { self.ritmo.aceita_novo(agora) } else { self.ritmo.precisa_repetir(agora) };
        if cod.pedidos > 0 && vai {
            let chave = self.ritmo.codificando(agora);
            cod.codificar(nv12, agora, self.ritmo.intervalo_ms(), chave)?;
            self.novo = false;
        }
        Ok(())
    }

    unsafe fn saida(&mut self, ger: u32) -> Result<(), Erro> {
        let Some(cod) = self.cod.as_mut().filter(|c| c.ger == ger) else { return Ok(()) };
        if let Some((chave, ts, dados)) = cod.tirar()? {
            comum::pacote(chave, ts, &self.sps.completar(chave, dados));
        }
        Ok(())
    }
}
