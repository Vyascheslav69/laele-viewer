#![allow(non_upper_case_globals)] // os nomes dos eventos do Media Foundation
// Teste (spike) da opção A do docs/migracao-rust.md, seção 10: capturar com WGC e codificar com Media Foundation
// (NVENC/QSV/AMF por trás) fora do Chromium, mandando ao relay no protocolo de sempre, para medir o ganho de CPU
// com broadcaster/medir (--publicador). Só vídeo, só Windows; não entra no app.
//
// Uso: captura-windows --servidor ws://127.0.0.1:8790/ws/publish --janela "laele medir" --res 1080 --fps 30
//      [--nome medir --senha medir] [--tela]   (CAPTURA_TELA=1: a tela, CAPTURA_DDA=1: duplicação de tela do DXGI)
use std::net::TcpStream;
use std::sync::mpsc;
use std::time::Instant;

use tungstenite::{stream::MaybeTlsStream, Message, WebSocket};
use windows::core::{factory, IInspectable, Interface, HSTRING, PWSTR};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIKeyedMutex, IDXGIResource, IDXGIOutput1, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO};
use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

type Erro = Box<dyn std::error::Error>;

enum Aviso {
    Quadro,
    Copia(usize), // quadro da duplicação de tela (DXGI), já copiado para copias[i]
    PedeEntrada,
    TemSaida,
}

// Os objetos COM do codificador assíncrono são de várias threads; o windows-rs não sabe disso.
struct Enviavel<T>(T);
unsafe impl<T> Send for Enviavel<T> {}

fn arg(nome: &str, padrao: &str) -> String {
    let a: Vec<String> = std::env::args().collect();
    a.iter().position(|x| x == &format!("--{nome}")).and_then(|i| a.get(i + 1).cloned()).unwrap_or(padrao.into())
}

// Igual ao fitSize do renderer.js: cabe na resolução mantendo a proporção, nunca aumenta, dimensões pares.
fn caber(w: i32, h: i32, res: u32) -> (u32, u32) {
    let largura_max = match res { 1080 => 1920.0, 720 => 1280.0, _ => 854.0 };
    let escala = f64::min(1.0, f64::min(largura_max / w as f64, res as f64 / h as f64));
    let par = |v: f64| ((v * escala / 2.0).round() * 2.0) as u32;
    (par(w as f64), par(h as f64))
}

fn main() -> Result<(), Erro> {
    let servidor = arg("servidor", "ws://127.0.0.1:8790/ws/publish");
    let janela = arg("janela", "laele medir");
    let res: u32 = arg("res", "1080").parse()?;
    let fps: u32 = arg("fps", "30").parse()?;
    // Mesma tabela do renderer.js (BITRATE, ×1,5 em 60 fps).
    let bitrate = match res { 1080 => 4_000_000, 720 => 2_500_000, _ => 1_200_000 } * if fps == 60 { 3 } else { 2 } / 2;

    // ---------- relay: hello / ok / config (protocolo atual, sem mudança) ----------
    let (mut ws, _) = tungstenite::connect(&servidor)?;
    let hello = format!(r#"{{"name":"{}","password":"{}"}}"#, arg("nome", "medir"), arg("senha", "medir"));
    ws.send(Message::Text(hello.into()))?;
    let resposta = ws.read()?.into_text()?.to_string();
    if !resposta.contains(r#""ok""#) {
        return Err(format!("o relay recusou: {resposta}").into());
    }
    ws.send(Message::Text(r#"{"type":"config","video":{"codec":"avc1.64002A"}}"#.into()))?;
    if let MaybeTlsStream::Plain(s) = ws.get_mut() {
        s.set_nonblocking(true)?;
    }

    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;

        // ---------- Direct3D 11 ----------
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
        let device: ID3D11Device = device.unwrap();
        let contexto: ID3D11DeviceContext = contexto.unwrap();
        let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true); // o Media Foundation usa o mesmo device

        // ---------- captura (Windows.Graphics.Capture) ----------
        let hwnd = FindWindowW(None, &HSTRING::from(&janela))?;
        // CAPTURA_DDA no ambiente: a tela pela duplicação de tela do DXGI em vez do WGC.
        let dda = std::env::var_os("CAPTURA_DDA").is_some();
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        // --tela (ou CAPTURA_TELA no ambiente): a tela onde a janela está, em vez da janela (para comparar o atraso dos dois caminhos do WGC).
        let item: GraphicsCaptureItem = if dda || std::env::args().any(|a| a == "--tela") || std::env::var_os("CAPTURA_TELA").is_some() {
            interop.CreateForMonitor(MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY))?
        } else {
            interop.CreateForWindow(hwnd)?
        };
        let tamanho = item.Size()?;
        let d3d: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)?.cast()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, tamanho)?;
        let sessao = pool.CreateCaptureSession(&item)?;
        let _ = sessao.SetIsBorderRequired(false); // sem a moldura amarela (o Windows pode negar; tanto faz aqui)
        let _ = sessao.SetMinUpdateInterval(TimeSpan { Duration: 10_000_000 / 120 });
        let (tx, rx) = mpsc::channel::<Aviso>();
        let tx_quadro = tx.clone();
        pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |_, _| {
            let _ = tx_quadro.send(Aviso::Quadro);
            Ok(())
        }))?;
        let mut copias: Vec<ID3D11Texture2D> = Vec::new();
        if dda {
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
            let adaptador = device.cast::<IDXGIDevice>()?.GetAdapter()?;
            let mut saida_dxgi = None;
            for i in 0.. {
                let Ok(o) = adaptador.EnumOutputs(i) else { break };
                if o.GetDesc()?.Monitor == monitor {
                    saida_dxgi = Some(o);
                    break;
                }
            }
            // Device próprio: AcquireNextFrame segura a trava do device enquanto espera e travaria o codificador.
            // O quadro passa por texturas compartilhadas com trava (keyed mutex) entre os dois devices.
            let mut dev2 = None;
            let mut ctx2 = None;
            D3D11CreateDevice(&adaptador, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut dev2), None, Some(&mut ctx2))?;
            let (dev2, ctx2): (ID3D11Device, ID3D11DeviceContext) = (dev2.unwrap(), ctx2.unwrap());
            let dup = saida_dxgi.ok_or("a tela não está nesta placa de vídeo")?.cast::<IDXGIOutput1>()?.DuplicateOutput(&dev2)?;
            let mut copias2: Vec<ID3D11Texture2D> = Vec::new();
            for _ in 0..3 {
                let mut t = None;
                device.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: tamanho.Width as u32,
                        Height: tamanho.Height as u32,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                        MiscFlags: D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut t),
                )?;
                let t: ID3D11Texture2D = t.unwrap();
                let mut t2: Option<ID3D11Texture2D> = None;
                dev2.OpenSharedResource(t.cast::<IDXGIResource>()?.GetSharedHandle()?, &mut t2)?;
                copias2.push(t2.unwrap());
                copias.push(t);
            }
            let (dup, ctx, cs, txd) = (Enviavel(dup), Enviavel(ctx2), Enviavel(copias2), tx.clone());
            std::thread::spawn(move || {
                let (dup, ctx, cs) = (dup, ctx, cs);
                let mut k = 0;
                loop {
                    let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
                    let mut recurso = None;
                    match dup.0.AcquireNextFrame(500, &mut info, &mut recurso) {
                        Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => continue,
                        Err(e) => {
                            eprintln!("duplicação de tela parou: {e}");
                            break;
                        }
                        Ok(()) => {}
                    }
                    // LastPresentTime 0: só o mouse mexeu.
                    if let (true, Some(t)) = (info.LastPresentTime != 0, recurso.and_then(|r| r.cast::<ID3D11Texture2D>().ok())) {
                        let trava = cs.0[k].cast::<IDXGIKeyedMutex>().unwrap();
                        let _ = trava.AcquireSync(0, u32::MAX);
                        ctx.0.CopyResource(&cs.0[k], &t);
                        let _ = trava.ReleaseSync(0);
                        if txd.send(Aviso::Copia(k)).is_err() {
                            break;
                        }
                        k = (k + 1) % cs.0.len();
                    }
                    let _ = dup.0.ReleaseFrame();
                }
            });
        }

        // ---------- conversão BGRA -> NV12 (e escala) na GPU ----------
        let (w, h) = caber(tamanho.Width, tamanho.Height, res);
        let video: ID3D11VideoDevice = device.cast()?;
        let video_ctx: ID3D11VideoContext = contexto.cast()?;
        let enumerador = video.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL { Numerator: fps, Denominator: 1 },
            InputWidth: tamanho.Width as u32,
            InputHeight: tamanho.Height as u32,
            OutputFrameRate: DXGI_RATIONAL { Numerator: fps, Denominator: 1 },
            OutputWidth: w,
            OutputHeight: h,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        })?;
        let processador = video.CreateVideoProcessor(&enumerador, 0)?;
        // Entrada RGB 0-255; saída BT.709 16-235 (bits: YCbCr_Matrix = 709, Nominal_Range = 16-235).
        video_ctx.VideoProcessorSetStreamColorSpace(&processador, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 });
        video_ctx.VideoProcessorSetOutputColorSpace(&processador, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0b01_0100 });
        video_ctx.VideoProcessorSetStreamAutoProcessingMode(&processador, 0, false);
        let mut saidas = Vec::new(); // anel de texturas NV12: o codificador pode segurar uma enquanto trabalha
        for _ in 0..4 {
            let mut tex = None;
            device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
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
            let tex: ID3D11Texture2D = tex.unwrap();
            let mut vista = None;
            video.CreateVideoProcessorOutputView(
                &tex,
                &enumerador,
                &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, ..Default::default() },
                Some(&mut vista),
            )?;
            saidas.push((tex, vista.unwrap()));
        }

        // ---------- codificador H.264 por hardware (Media Foundation) ----------
        let mut lista: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut quantos = 0u32;
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 }),
            Some(&MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 }),
            &mut lista,
            &mut quantos,
        )?;
        if quantos == 0 {
            return Err("nenhum codificador H.264 por hardware".into());
        }
        let ativador = (*lista).clone().unwrap();
        for i in 0..quantos as usize {
            std::ptr::drop_in_place(lista.add(i));
        }
        CoTaskMemFree(Some(lista as _));
        let mut nome = PWSTR::null();
        let mut n = 0;
        if ativador.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut nome, &mut n).is_ok() {
            eprintln!("codificador: {}", nome.to_string()?);
            CoTaskMemFree(Some(nome.0 as _));
        }
        let mft: IMFTransform = ativador.ActivateObject()?;
        mft.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
        let mut token = 0;
        let mut gerente = None;
        MFCreateDXGIDeviceManager(&mut token, &mut gerente)?;
        let gerente = gerente.unwrap();
        gerente.ResetDevice(&device, token)?;
        mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, gerente.as_raw() as usize)?;

        let codec: ICodecAPI = mft.cast()?;
        codec.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true))?;
        let _ = codec.SetValue(&CODECAPI_AVEncCommonRateControlMode, &VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32));
        let _ = codec.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bitrate as u32));
        let _ = codec.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &VARIANT::from(0u32));
        let _ = codec.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(fps * 2));

        let tipo = |sub: windows::core::GUID| -> Result<IMFMediaType, Erro> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &sub)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, (w as u64) << 32 | h as u64)?;
            t.SetUINT64(&MF_MT_FRAME_RATE, (fps as u64) << 32 | 1)?;
            t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, 1 << 32 | 1)?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            Ok(t)
        };
        let saida = tipo(MFVideoFormat_H264)?;
        saida.SetUINT32(&MF_MT_AVG_BITRATE, bitrate as u32)?;
        saida.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        mft.SetOutputType(0, &saida, 0)?;
        let entrada = tipo(MFVideoFormat_NV12)?;
        entrada.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        entrada.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        mft.SetInputType(0, &entrada, 0)?;
        let fornece = mft.GetOutputStreamInfo(0)?.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;

        // Eventos do codificador (pede entrada / tem saída) chegam numa thread à parte, pelo mesmo canal dos quadros.
        let eventos = Enviavel(mft.cast::<IMFMediaEventGenerator>()?);
        std::thread::spawn(move || {
            let eventos = eventos;
            while let Ok(ev) = eventos.0.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)) {
                let aviso = match MF_EVENT_TYPE(ev.GetType().unwrap_or(0) as i32) {
                    METransformNeedInput => Aviso::PedeEntrada,
                    METransformHaveOutput => Aviso::TemSaida,
                    _ => continue,
                };
                if tx.send(aviso).is_err() {
                    break;
                }
            }
        });

        if !dda {
            sessao.StartCapture()?;
        }
        eprintln!("transmitindo: janela {}x{} -> {w}x{h} {fps} fps, {} Mbps", tamanho.Width, tamanho.Height, bitrate as f64 / 1e6);

        // ---------- laço: mesmo ritmo do renderer.js (cada quadro novo vai direto, média de fps por segundo) ----------
        let inicio = Instant::now();
        // Timestamp no protocolo = hora do relógio (µs desde 1970) em que o quadro chegou da captura: o medidor
        // compara com o relógio desenhado no padrão e separa captura de codificar + rede.
        let inicio_us = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs_f64() * 1e6;
        let intervalo = 1000.0 / fps as f64;
        let mut devido = 0.0f64;
        let mut ultima_chave = f64::NEG_INFINITY;
        let mut pedidos = 0u32;
        let mut anel = 0usize;
        let mut sps_pps: Vec<u8> = Vec::new();
        // Espera no codificador (ms), mediana a cada 5 s. A captura o medidor separa pelo timestamp.
        let mut esperas = Vec::new();
        // shortcut: sem o relógio que repete o último quadro com a tela parada (o padrão de teste nunca para);
        // o app de verdade precisa dele para quem entra no meio de uma tela parada.
        for aviso in rx {
            match aviso {
                Aviso::PedeEntrada => pedidos += 1,
                aviso @ (Aviso::Quadro | Aviso::Copia(_)) => {
                    let quadro = match aviso {
                        Aviso::Copia(_) => None,
                        _ => {
                            let mut ultimo = None;
                            while let Ok(q) = pool.TryGetNextFrame() {
                                ultimo = Some(q);
                            }
                            let Some(q) = ultimo else { continue };
                            Some(q)
                        }
                    };
                    let agora = inicio.elapsed().as_secs_f64() * 1000.0;
                    if pedidos == 0 || agora < devido - intervalo / 2.0 {
                        continue; // codificador ocupado ou cedo demais: este quadro fica de fora
                    }
                    devido = devido.max(agora) + intervalo;
                    let mut travada = None;
                    let textura: ID3D11Texture2D = match (&quadro, aviso) {
                        (Some(q), _) => q.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?,
                        (None, Aviso::Copia(k)) => {
                            let t = copias[k].clone();
                            let trava = t.cast::<IDXGIKeyedMutex>()?;
                            trava.AcquireSync(0, 100)?;
                            travada = Some(trava);
                            t
                        }
                        _ => continue,
                    };
                    let mut vista_entrada = None;
                    video.CreateVideoProcessorInputView(
                        &textura,
                        &enumerador,
                        &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() },
                        Some(&mut vista_entrada),
                    )?;
                    let (tex, vista_saida) = &saidas[anel];
                    anel = (anel + 1) % saidas.len();
                    let fluxo = D3D11_VIDEO_PROCESSOR_STREAM {
                        Enable: true.into(),
                        pInputSurface: std::mem::ManuallyDrop::new(vista_entrada),
                        ..Default::default()
                    };
                    let r = video_ctx.VideoProcessorBlt(&processador, vista_saida, 0, std::slice::from_ref(&fluxo));
                    drop(std::mem::ManuallyDrop::into_inner(fluxo.pInputSurface));
                    if let Some(t) = travada {
                        t.ReleaseSync(0)?;
                    }
                    r?;
                    drop(quadro);

                    let amostra = MFCreateSample()?;
                    amostra.AddBuffer(&MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, tex, 0, false)?)?;
                    amostra.SetSampleTime((agora * 10_000.0) as i64)?;
                    amostra.SetSampleDuration((intervalo * 10_000.0) as i64)?;
                    if agora - ultima_chave >= 2000.0 {
                        ultima_chave = agora;
                        codec.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32))?;
                    }
                    mft.ProcessInput(0, &amostra, 0)?;
                    pedidos -= 1;
                }
                Aviso::TemSaida => {
                    let info = mft.GetOutputStreamInfo(0)?;
                    let mut buf = MFT_OUTPUT_DATA_BUFFER::default();
                    if !fornece {
                        let a = MFCreateSample()?;
                        a.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(1 << 20))?)?;
                        buf.pSample = std::mem::ManuallyDrop::new(Some(a));
                    }
                    let mut status = 0;
                    let r = mft.ProcessOutput(0, std::slice::from_mut(&mut buf), &mut status);
                    let amostra = std::mem::ManuallyDrop::into_inner(buf.pSample);
                    drop(std::mem::ManuallyDrop::into_inner(buf.pEvents));
                    match r {
                        Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                            mft.SetOutputType(0, &mft.GetOutputAvailableType(0, 0)?, 0)?;
                            continue;
                        }
                        Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => continue,
                        Err(e) => return Err(e.into()),
                        Ok(()) => {}
                    }
                    let Some(amostra) = amostra else { continue };
                    let chave = amostra.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
                    let tempo_us = amostra.GetSampleTime()? as f64 / 10.0;
                    esperas.push(inicio.elapsed().as_secs_f64() * 1000.0 - tempo_us / 1000.0);
                    if esperas.len() == 5 * fps as usize {
                        eprintln!("codificador: {:.1} ms (mediana)", mediana(&mut esperas));
                        esperas.clear();
                    }
                    let buffer = amostra.ConvertToContiguousBuffer()?;
                    let mut p = std::ptr::null_mut();
                    let mut len = 0u32;
                    buffer.Lock(&mut p, None, Some(&mut len))?;
                    let dados = std::slice::from_raw_parts(p, len as usize).to_vec();
                    buffer.Unlock()?;
                    let mut msg = Vec::with_capacity(9 + sps_pps.len() + dados.len());
                    msg.push(if chave { 0 } else { 1 });
                    msg.extend_from_slice(&(inicio_us + tempo_us).to_le_bytes());
                    if chave {
                        // Protocolo: SPS/PPS em todo quadro-chave. Guarda os do primeiro e completa os que vierem sem.
                        let (tem, params) = sps_pps_do_inicio(&dados);
                        if tem {
                            sps_pps = params;
                        } else {
                            msg.extend_from_slice(&sps_pps);
                        }
                    }
                    msg.extend_from_slice(&dados);
                    enviar(&mut ws, msg)?;
                }
            }
        }
    }
    Ok(())
}

fn mediana(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(f64::NAN)
}

// Unidades NAL do começo do quadro (Annex B) até o primeiro pedaço de imagem: devolve se tem SPS e PPS, e os dois.
fn sps_pps_do_inicio(d: &[u8]) -> (bool, Vec<u8>) {
    let mut inicios = Vec::new();
    let mut i = 0;
    while i + 3 < d.len() {
        if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            let tipo = d[i + 3] & 0x1f;
            inicios.push((i + 3, tipo));
            if (1..=5).contains(&tipo) {
                break;
            }
            i += 3;
        }
        i += 1;
    }
    let mut params = Vec::new();
    let (mut sps, mut pps) = (false, false);
    for (k, &(ini, tipo)) in inicios.iter().enumerate() {
        if tipo == 7 || tipo == 8 {
            let fim = inicios.get(k + 1).map_or(d.len(), |&(p, _)| p - 3);
            let fim = if fim > ini && d[fim - 1] == 0 { fim - 1 } else { fim };
            params.extend_from_slice(&[0, 0, 0, 1]);
            params.extend_from_slice(&d[ini..fim]);
            sps |= tipo == 7;
            pps |= tipo == 8;
        }
    }
    (sps && pps, params)
}

// Socket não bloqueante: o que não couber agora fica na fila do tungstenite e sai no próximo envio.
fn enviar(ws: &mut WebSocket<MaybeTlsStream<TcpStream>>, msg: Vec<u8>) -> Result<(), Erro> {
    let ocupado = |e: &tungstenite::Error| matches!(e, tungstenite::Error::Io(io) if io.kind() == std::io::ErrorKind::WouldBlock);
    match ws.send(Message::Binary(msg.into())) {
        Err(e) if !ocupado(&e) => return Err(e.into()),
        _ => {}
    }
    // Lê (e descarta) o que o relay mandar: contagem de espectadores, evitar-h264.
    loop {
        match ws.read() {
            Ok(_) => {}
            Err(e) if ocupado(&e) => return Ok(()),
            Err(e) => return Err(e.into()),
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    #[test]
    fn acha_sps_pps() {
        let q = [0, 0, 0, 1, 0x09, 0xf0, 0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 9];
        assert_eq!(sps_pps_do_inicio(&q), (true, vec![0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3]));
        assert!(!sps_pps_do_inicio(&[0, 0, 0, 1, 0x65, 9]).0);
        assert_eq!(caber(1920, 1080, 720), (1280, 720));
        assert_eq!(caber(2560, 1080, 1080), (1920, 810));
    }
}
