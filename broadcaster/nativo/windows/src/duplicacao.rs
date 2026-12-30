// Tela pela duplicação do DXGI. O WGC, só de estar ligado, troca o ponteiro de hardware por um desenhado na imagem, e
// em alguns jogos em tela cheia ele some para quem joga. Aqui o ponteiro continua de hardware e vem separado da
// imagem; quem o desenha no vídeo é o Conversor.
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{Error, Interface, Result};
use windows::Win32::Foundation::{E_ACCESSDENIED, E_FAIL, HMODULE};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_ROTATE90, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::HMONITOR;

use crate::captura::{Aviso, Enviavel};
use crate::ponteiro_bgra;

const INTERVALO: Duration = Duration::from_micros(1_000_000 / 120); // até 120 quadros/s, como no WGC
const ESPERA: Duration = Duration::from_millis(250);
const MAX_FALHAS: u32 = 20; // ~5 s sem conseguir voltar: passa para o WGC

/// O último estado da tela. A textura é compartilhada entre dois devices: só ler com a trava (IDXGIKeyedMutex, chave 0).
#[derive(Clone, Default)]
pub struct Tela {
    pub textura: Option<ID3D11Texture2D>,
    pub ponteiro: Option<ID3D11Texture2D>,
    pub x: i32,
    pub y: i32,
    pub visivel: bool,
}

struct Estado {
    parar: AtomicBool,
    avisado: AtomicBool, // já há um Aviso::Quadro na fila: não empilha outro
    tela: Mutex<Enviavel<Tela>>,
}

pub struct Duplicacao {
    estado: Arc<Estado>,
    fio: Option<JoinHandle<()>>,
}

impl Duplicacao {
    /// Devolve também o tamanho da tela. Erro (tela em outra placa, girada, limite do Windows): quem chama usa o WGC.
    pub unsafe fn abrir(device: &ID3D11Device, monitor: HMONITOR, ger: u32, tx: &Sender<Aviso>) -> Result<(Duplicacao, (u32, u32))> {
        // Device próprio: AcquireNextFrame segura a trava do device enquanto espera e travaria o codificador.
        let adaptador = device.cast::<IDXGIDevice>()?.GetAdapter()?;
        let (mut dev, mut ctx) = (None, None);
        D3D11CreateDevice(
            &adaptador,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut dev),
            None,
            Some(&mut ctx),
        )?;
        let (Some(dev), Some(ctx)) = (dev, ctx) else { return Err(Error::new(E_FAIL, "sem device")) };
        let estado = Arc::new(Estado { parar: AtomicBool::new(false), avisado: AtomicBool::new(false), tela: Mutex::new(Enviavel(Tela::default())) });
        let mut fio = Fio { principal: device.clone(), dev, ctx, monitor, ger, tx: tx.clone(), estado: estado.clone(), aberta: None };
        let aberta = fio.duplicar()?;
        let tamanho = aberta.tamanho;
        fio.aberta = Some(aberta);
        let fio = Enviavel(fio);
        let fio = std::thread::spawn(move || {
            let mut fio = fio;
            unsafe { fio.0.rodar() }
        });
        Ok((Duplicacao { estado, fio: Some(fio) }, tamanho))
    }

    pub fn tela(&self) -> Tela {
        self.estado.avisado.store(false, Ordering::SeqCst); // antes de ler: o que mudar daqui em diante avisa de novo
        self.estado.tela.lock().unwrap().0.clone()
    }
}

impl Drop for Duplicacao {
    // Espera a thread sair: o Windows só aceita uma duplicação da mesma tela por processo.
    fn drop(&mut self) {
        self.estado.parar.store(true, Ordering::SeqCst);
        if let Some(f) = self.fio.take() {
            let _ = f.join();
        }
    }
}

struct Aberta {
    dup: IDXGIOutputDuplication,
    tamanho: (u32, u32),
    destino: ID3D11Texture2D,  // a textura compartilhada vista pelo device da duplicação
    entregue: ID3D11Texture2D, // a mesma, vista pelo device principal
    primeiro: bool,
}

struct Fio {
    principal: ID3D11Device,
    dev: ID3D11Device,
    ctx: ID3D11DeviceContext,
    monitor: HMONITOR,
    ger: u32,
    tx: Sender<Aviso>,
    estado: Arc<Estado>,
    aberta: Option<Aberta>,
}

impl Fio {
    unsafe fn duplicar(&self) -> Result<Aberta> {
        let adaptador = self.dev.cast::<IDXGIDevice>()?.GetAdapter()?;
        let mut i = 0;
        let saida = loop {
            let Ok(s) = adaptador.EnumOutputs(i) else { return Err(Error::new(E_FAIL, "a tela não está na placa de vídeo do codificador")) };
            if s.GetDesc()?.Monitor == self.monitor {
                break s.cast::<IDXGIOutput1>()?;
            }
            i += 1;
        };
        let dup = saida.DuplicateOutput(&self.dev)?;
        let d = dup.GetDesc();
        // shortcut: tela girada fica no WGC (a duplicação entrega sem girar); girar no Conversor se alguém precisar.
        if d.Rotation.0 >= DXGI_MODE_ROTATION_ROTATE90.0 {
            return Err(Error::new(E_FAIL, "tela girada"));
        }
        let tamanho = (d.ModeDesc.Width, d.ModeDesc.Height);
        let destino = textura(&self.dev, tamanho, D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0 as u32, None)?;
        let mut entregue = None;
        self.principal.OpenSharedResource(destino.cast::<IDXGIResource>()?.GetSharedHandle()?, &mut entregue)?;
        let entregue = entregue.ok_or_else(|| Error::new(E_FAIL, "sem textura compartilhada"))?;
        Ok(Aberta { dup, tamanho, destino, entregue, primeiro: true })
    }

    unsafe fn rodar(&mut self) {
        let mut falhas = 0;
        while !self.estado.parar.load(Ordering::SeqCst) {
            if self.aberta.is_none() {
                if falhas >= MAX_FALHAS {
                    let _ = self.tx.send(Aviso::Reserva(self.ger));
                    return;
                }
                match self.duplicar() {
                    Ok(a) => self.aberta = Some(a),
                    Err(e) => {
                        // Acesso negado: tela de bloqueio ou do UAC. Volta sozinho quando ela fecha, sem limite.
                        if e.code() != E_ACCESSDENIED {
                            falhas += 1;
                        }
                        std::thread::sleep(ESPERA);
                        continue;
                    }
                }
            }
            let inicio = Instant::now();
            match self.quadro() {
                Ok(novo) => {
                    falhas = 0;
                    if novo {
                        if !self.estado.avisado.swap(true, Ordering::SeqCst) && self.tx.send(Aviso::Quadro(self.ger)).is_err() {
                            return;
                        }
                        std::thread::sleep(INTERVALO.saturating_sub(inicio.elapsed()));
                    }
                }
                // Normal quando o jogo entra ou sai da tela cheia ou muda a resolução: abre de novo.
                Err(e) => {
                    if falhas == 0 {
                        eprintln!("duplicação de tela interrompida, abrindo de novo: {e}");
                    } else {
                        std::thread::sleep(ESPERA);
                    }
                    falhas += 1;
                    self.aberta = None;
                    self.estado.tela.lock().unwrap().0.visivel = false;
                }
            }
        }
    }

    /// Espera uma mudança (imagem ou ponteiro) e guarda em `estado`; false se nada mudou.
    unsafe fn quadro(&mut self) -> Result<bool> {
        let Some(a) = self.aberta.as_mut() else { return Ok(false) };
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut recurso = None;
        match a.dup.AcquireNextFrame(100, &mut info, &mut recurso) {
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
            r => r?,
        }
        // LastPresentTime 0: só o ponteiro mexeu.
        let imagem = a.primeiro || info.LastPresentTime != 0;
        if imagem {
            let origem = recurso.ok_or_else(|| Error::new(E_FAIL, "quadro sem imagem"))?.cast::<ID3D11Texture2D>()?;
            let trava = a.destino.cast::<IDXGIKeyedMutex>()?;
            trava.AcquireSync(0, u32::MAX)?;
            self.ctx.CopyResource(&a.destino, &origem);
            trava.ReleaseSync(0)?;
            a.primeiro = false;
        }
        let forma = if info.PointerShapeBufferSize > 0 { forma(&a.dup, &self.principal, info.PointerShapeBufferSize)? } else { None };
        let mexeu = info.LastMouseUpdateTime != 0;
        {
            let mut tela = self.estado.tela.lock().unwrap();
            let tela = &mut tela.0;
            if imagem {
                tela.textura = Some(a.entregue.clone());
            }
            if forma.is_some() {
                tela.ponteiro = forma;
            }
            if mexeu {
                let p = info.PointerPosition;
                (tela.x, tela.y, tela.visivel) = (p.Position.x, p.Position.y, p.Visible.as_bool());
            }
        }
        a.dup.ReleaseFrame()?;
        Ok(imagem || mexeu)
    }
}

/// O desenho do ponteiro como textura BGRA no device principal (None: formato desconhecido, fica o anterior).
unsafe fn forma(dup: &IDXGIOutputDuplication, device: &ID3D11Device, bytes: u32) -> Result<Option<ID3D11Texture2D>> {
    let mut dados = vec![0u8; bytes as usize];
    let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
    let mut precisa = 0;
    dup.GetFramePointerShape(bytes, dados.as_mut_ptr() as *mut c_void, &mut precisa, &mut info)?;
    let Some((bgra, altura)) = ponteiro_bgra(info.Type, info.Width as usize, info.Height as usize, info.Pitch as usize, &dados) else { return Ok(None) };
    textura(device, (info.Width, altura as u32), 0, Some(&bgra)).map(Some)
}

unsafe fn textura(device: &ID3D11Device, (w, h): (u32, u32), misc: u32, bgra: Option<&[u8]>) -> Result<ID3D11Texture2D> {
    let inicial = bgra.map(|b| D3D11_SUBRESOURCE_DATA { pSysMem: b.as_ptr() as *const c_void, SysMemPitch: w * 4, SysMemSlicePitch: 0 });
    let mut t = None;
    device.CreateTexture2D(
        &D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            MiscFlags: misc,
            ..Default::default()
        },
        inicial.as_ref().map(|i| i as *const _),
        Some(&mut t),
    )?;
    t.ok_or_else(|| Error::new(E_FAIL, "sem textura"))
}
