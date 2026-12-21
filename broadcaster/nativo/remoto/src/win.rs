// Windows: tela virtual (SudoVDA), SendInput e controles virtuais (ViGEmBus).
use std::collections::{HashMap, HashSet};
use std::io::BufRead;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{CloseHandle, HANDLE, LUID};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN};

use crate::evento;
use crate::protocolo::{no_retangulo, normalizar, tamanho_da_tela, tecla, Comando, Evento};

pub fn rodar() {
    let mut r = Remoto::new();
    evento(json!({ "evento": "pronto", "versao": env!("CARGO_PKG_VERSION"), "tela_virtual": r.vda.is_some(), "controle": vigem_client::Client::connect().is_ok() }));
    for linha in std::io::stdin().lock().lines() {
        let Ok(linha) = linha else { break };
        if linha.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Comando>(&linha) {
            Ok(Comando::Parar) => break,
            Ok(c) => unsafe { r.comando(c) },
            Err(e) => evento(json!({ "evento": "aviso", "mensagem": format!("comando inválido: {e}") })),
        }
    }
    unsafe { r.encerrar() };
}

struct Remoto {
    vda: Option<Arc<Vda>>,
    /// Tela virtual ligada: GUID, nome ("\\.\DISPLAYn") e a tela principal de antes (para devolver).
    tela: Option<(GUID, String, Option<String>)>,
    /// Retângulo da tela onde o mouse absoluto cai, e quando foi medido.
    area: Option<([i32; 4], Instant)>,
    teclas: HashSet<(u16, bool)>,
    botoes: HashSet<u8>,
    controles: Controles,
}

impl Remoto {
    fn new() -> Remoto {
        let vda = unsafe { Vda::abrir() }.map(Arc::new);
        if let Some(v) = &vda {
            v.vigiar();
        }
        Remoto { vda, tela: None, area: None, teclas: HashSet::new(), botoes: HashSet::new(), controles: Controles::default() }
    }

    unsafe fn comando(&mut self, c: Comando) {
        match c {
            Comando::Tela { largura, altura, fps } => self.criar_tela(largura, altura, fps),
            Comando::SemTela => self.tirar_tela(),
            Comando::In { e } => {
                for v in e.into_iter().take(256) {
                    if let Some(ev) = Evento::ler(v) {
                        self.entrada(ev);
                    }
                }
            }
            Comando::Parar => {}
        }
    }

    unsafe fn criar_tela(&mut self, largura: u32, altura: u32, fps: u32) {
        self.tirar_tela();
        let (largura, altura) = tamanho_da_tela(largura, altura);
        let fps = if fps >= 60 { 60 } else { 30 };
        let Some(vda) = self.vda.clone() else {
            return evento(json!({ "evento": "sem-tela", "motivo": "driver da tela virtual não instalado" }));
        };
        let principal = tela_principal();
        let guid = GUID::new().unwrap_or(GUID::from_u128(0x6c61656c_6576_6965_7765_720000000001));
        let Some(saida) = vda.adicionar(largura, altura, fps, guid) else {
            return evento(json!({ "evento": "sem-tela", "motivo": "o driver não criou a tela virtual" }));
        };
        // O Windows demora um pouco para mostrar a tela nova.
        let mut nome = None;
        for espera in [20, 40, 80, 160, 320, 640, 1000] {
            nome = nome_da_tela(saida);
            if nome.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(espera));
        }
        let Some(nome) = nome else {
            vda.remover(guid);
            return evento(json!({ "evento": "sem-tela", "motivo": "a tela virtual não apareceu no Windows" }));
        };
        ajustar_modo(&nome, largura, altura, fps);
        // Principal: janelas e jogos abrem nela (e não no monitor do PC, que ninguém está vendo).
        if !tornar_principal(&nome) {
            evento(json!({ "evento": "aviso", "mensagem": "não consegui deixar a tela virtual como principal" }));
        }
        self.tela = Some((guid, nome.clone(), principal));
        self.area = None;
        evento(json!({ "evento": "tela", "monitor": nome, "largura": largura, "altura": altura, "fps": fps }));
    }

    unsafe fn tirar_tela(&mut self) {
        let Some((guid, _, principal)) = self.tela.take() else { return };
        if let Some(vda) = &self.vda {
            vda.remover(guid);
        }
        std::thread::sleep(Duration::from_millis(300));
        if let Some(p) = principal {
            tornar_principal(&p);
        }
        self.area = None;
    }

    /// Onde o mouse absoluto cai: a tela virtual ou, sem ela, a principal. Medido de novo a cada segundo.
    unsafe fn area(&mut self) -> [i32; 4] {
        if let Some((r, t)) = self.area {
            if t.elapsed() < Duration::from_secs(1) {
                return r;
            }
        }
        let nome = self.tela.as_ref().map(|t| t.1.clone()).or_else(|| tela_principal());
        let r = nome.and_then(|n| retangulo(&n)).unwrap_or([0, 0, 1920, 1080]);
        self.area = Some((r, Instant::now()));
        r
    }

    unsafe fn entrada(&mut self, ev: Evento) {
        match ev {
            Evento::Mover { x, y } => {
                let (px, py) = no_retangulo(x, y, self.area());
                let (vx, vy) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
                let (vw, vh) = (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
                mouse(normalizar(px, vx, vw), normalizar(py, vy, vh), 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK);
            }
            Evento::Andar { x, y } => mouse(x, y, 0, MOUSEEVENTF_MOVE),
            Evento::Botao { b, d } => {
                if d == 1 {
                    self.botoes.insert(b);
                } else if !self.botoes.remove(&b) {
                    return;
                }
                botao(b, d == 1);
            }
            Evento::Rodinha { x, y } => {
                if y != 0 {
                    mouse(0, 0, y, MOUSEEVENTF_WHEEL);
                }
                if x != 0 {
                    mouse(0, 0, x, MOUSEEVENTF_HWHEEL);
                }
            }
            Evento::Tecla { c, d } => {
                let Some(k) = tecla(&c) else { return };
                if d == 1 {
                    self.teclas.insert(k);
                } else if !self.teclas.remove(&k) {
                    return;
                }
                teclado(k, d == 1);
            }
            Evento::Controle { i, b, lx, ly, rx, ry, lt, rt } => {
                let pad = vigem_client::XGamepad { buttons: vigem_client::XButtons(b), left_trigger: lt, right_trigger: rt, thumb_lx: lx, thumb_ly: ly, thumb_rx: rx, thumb_ry: ry };
                self.controles.atualizar(i, &pad);
            }
            Evento::ControleSaiu { i } => self.controles.tirar(i),
            Evento::Texto { s } => digitar(&s),
            Evento::Solta => self.soltar(),
        }
    }

    unsafe fn soltar(&mut self) {
        for k in std::mem::take(&mut self.teclas) {
            teclado(k, false);
        }
        for b in std::mem::take(&mut self.botoes) {
            botao(b, false);
        }
        self.controles.zerar();
    }

    unsafe fn encerrar(&mut self) {
        self.soltar();
        self.controles = Controles::default(); // desliga os controles virtuais
        self.tirar_tela();
    }
}

/* ---------- mouse e teclado ---------- */

/// Cada caractere como Unicode (KEYEVENTF_UNICODE): sai igual em qualquer layout de teclado do PC.
unsafe fn digitar(s: &str) {
    let mut eventos = Vec::new();
    for u in s.encode_utf16() {
        for solta in [false, true] {
            let flags = if solta { KEYEVENTF_UNICODE | KEYEVENTF_KEYUP } else { KEYEVENTF_UNICODE };
            eventos.push(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: u, dwFlags: flags, time: 0, dwExtraInfo: 0 } } });
        }
    }
    SendInput(&eventos, std::mem::size_of::<INPUT>() as i32);
}

unsafe fn mouse(dx: i32, dy: i32, dados: i32, flags: MOUSE_EVENT_FLAGS) {
    let i = INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: dados as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 } } };
    SendInput(&[i], std::mem::size_of::<INPUT>() as i32);
}

unsafe fn botao(b: u8, apertado: bool) {
    let (flags, dados) = match (b, apertado) {
        (0, true) => (MOUSEEVENTF_LEFTDOWN, 0),
        (0, false) => (MOUSEEVENTF_LEFTUP, 0),
        (1, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (1, false) => (MOUSEEVENTF_MIDDLEUP, 0),
        (2, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (2, false) => (MOUSEEVENTF_RIGHTUP, 0),
        (3, true) => (MOUSEEVENTF_XDOWN, 1), // XBUTTON1 (voltar)
        (3, false) => (MOUSEEVENTF_XUP, 1),
        (4, true) => (MOUSEEVENTF_XDOWN, 2), // XBUTTON2 (avançar)
        (_, _) => (MOUSEEVENTF_XUP, 2),
    };
    mouse(0, 0, dados, flags);
}

unsafe fn teclado((sc, estendida): (u16, bool), apertada: bool) {
    let mut flags = KEYEVENTF_SCANCODE;
    if estendida {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !apertada {
        flags |= KEYEVENTF_KEYUP;
    }
    let i = INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: sc, dwFlags: flags, time: 0, dwExtraInfo: 0 } } };
    SendInput(&[i], std::mem::size_of::<INPUT>() as i32);
}

/* ---------- controles virtuais (ViGEmBus) ---------- */

#[derive(Default)]
struct Controles {
    cliente: Option<Rc<vigem_client::Client>>,
    sem_driver: bool,
    alvos: HashMap<u8, vigem_client::Xbox360Wired<Rc<vigem_client::Client>>>,
}

impl Controles {
    fn atualizar(&mut self, i: u8, pad: &vigem_client::XGamepad) {
        if !self.alvos.contains_key(&i) {
            if self.cliente.is_none() && !self.sem_driver {
                match vigem_client::Client::connect() {
                    Ok(c) => self.cliente = Some(Rc::new(c)),
                    Err(e) => {
                        self.sem_driver = true;
                        evento(json!({ "evento": "aviso", "mensagem": format!("controle: driver ViGEmBus não encontrado ({e:?})"), "sem_controle": true }));
                    }
                }
            }
            let Some(c) = &self.cliente else { return };
            let mut alvo = vigem_client::Xbox360Wired::new(c.clone(), vigem_client::TargetId::XBOX360_WIRED);
            if let Err(e) = alvo.plugin().and_then(|_| alvo.wait_ready()) {
                return evento(json!({ "evento": "aviso", "mensagem": format!("controle {i}: não liguei ({e:?})") }));
            }
            self.alvos.insert(i, alvo);
        }
        if let Some(alvo) = self.alvos.get_mut(&i) {
            let _ = alvo.update(pad);
        }
    }
    fn tirar(&mut self, i: u8) {
        self.alvos.remove(&i); // drop = desconecta
    }
    fn zerar(&mut self) {
        for alvo in self.alvos.values_mut() {
            let _ = alvo.update(&vigem_client::XGamepad::default());
        }
    }
}

/* ---------- tela virtual (driver SudoVDA: github.com/SudoMaker/SudoVDA) ---------- */

// {e5bcc234-1e0c-418a-a0d4-ef8b7501414d}
const INTERFACE_VDA: GUID = GUID::from_u128(0xe5bcc234_1e0c_418a_a0d4_ef8b7501414d);
const fn ctl(f: u32) -> u32 {
    (0x22 << 16) | (f << 2) // CTL_CODE(FILE_DEVICE_UNKNOWN, f, METHOD_BUFFERED, FILE_ANY_ACCESS)
}
const IOCTL_ADD: u32 = ctl(0x800);
const IOCTL_REMOVE: u32 = ctl(0x801);
const IOCTL_WATCHDOG: u32 = ctl(0x803);
const IOCTL_PING: u32 = ctl(0x888);
const IOCTL_VERSION: u32 = ctl(0x8FF);

#[repr(C)]
struct AddParams {
    largura: u32,
    altura: u32,
    fps: u32,
    guid: GUID,
    nome: [u8; 14],
    serie: [u8; 14],
}
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct AddOut {
    adaptador: LUID,
    alvo: u32,
}

struct Vda {
    h: HANDLE,
    parar: AtomicBool,
}
unsafe impl Send for Vda {}
unsafe impl Sync for Vda {}

impl Vda {
    unsafe fn abrir() -> Option<Vda> {
        let lista = SetupDiGetClassDevsW(Some(&INTERFACE_VDA), PCWSTR::null(), None, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE).ok()?;
        let mut achado = None;
        let mut i = 0;
        loop {
            let mut dados = SP_DEVICE_INTERFACE_DATA { cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32, ..Default::default() };
            if SetupDiEnumDeviceInterfaces(lista, None, &INTERFACE_VDA, i, &mut dados).is_err() {
                break;
            }
            i += 1;
            let mut tamanho = 0u32;
            let _ = SetupDiGetDeviceInterfaceDetailW(lista, &dados, None, 0, Some(&mut tamanho), None);
            if tamanho == 0 {
                continue;
            }
            // Buffer alinhado: cbSize é do cabeçalho (8 em 64 bits), o caminho vem logo depois.
            let mut buf = vec![0u64; (tamanho as usize).div_ceil(8)];
            let det = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*det).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(lista, &dados, Some(det), tamanho, None, None).is_err() {
                continue;
            }
            let caminho = PCWSTR((*det).DevicePath.as_ptr());
            if let Ok(h) = CreateFileW(caminho, (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None) {
                achado = Some(h);
                break;
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(lista);
        let vda = Vda { h: achado?, parar: AtomicBool::new(false) };
        // Protocolo do driver: versão 0.x, com x >= 2 (a mesma conversa que o Apollo usa).
        let mut v = [0u8; 4];
        let ok = vda.io(IOCTL_VERSION, None, Some((v.as_mut_ptr() as _, 4)));
        if !ok || v[0] != 0 || v[1] < 2 {
            evento(json!({ "evento": "aviso", "mensagem": format!("driver da tela virtual com versão incompatível ({}.{}.{})", v[0], v[1], v[2]) }));
            return None;
        }
        Some(vda)
    }

    unsafe fn io(&self, codigo: u32, entrada: Option<(*const core::ffi::c_void, u32)>, saida: Option<(*mut core::ffi::c_void, u32)>) -> bool {
        let mut n = 0u32;
        DeviceIoControl(
            self.h,
            codigo,
            entrada.map(|e| e.0),
            entrada.map_or(0, |e| e.1),
            saida.map(|s| s.0),
            saida.map_or(0, |s| s.1),
            Some(&mut n),
            None,
        )
        .is_ok()
    }

    /// O driver tira as telas virtuais se ninguém der sinal de vida (o app travou ou fechou sem limpar): ping a cada
    /// um terço do prazo.
    fn vigiar(self: &Arc<Self>) {
        let mut cao = [0u32; 2];
        let ok = unsafe { self.io(IOCTL_WATCHDOG, None, Some((cao.as_mut_ptr() as _, 8))) };
        if !ok || cao[0] == 0 {
            return;
        }
        let intervalo = Duration::from_millis(cao[0] as u64 * 1000 / 3);
        let eu = self.clone();
        std::thread::spawn(move || {
            while !eu.parar.load(Ordering::Relaxed) {
                unsafe { eu.io(IOCTL_PING, None, None) };
                std::thread::sleep(intervalo);
            }
        });
    }

    unsafe fn adicionar(&self, largura: u32, altura: u32, fps: u32, guid: GUID) -> Option<AddOut> {
        let mut p = AddParams { largura, altura, fps, guid, nome: [0; 14], serie: [0; 14] };
        p.nome[..11].copy_from_slice(b"laele viewe");
        p.serie[..6].copy_from_slice(b"laele1");
        let mut out = AddOut::default();
        let ok = self.io(IOCTL_ADD, Some((&p as *const _ as _, std::mem::size_of::<AddParams>() as u32)), Some((&mut out as *mut _ as _, std::mem::size_of::<AddOut>() as u32)));
        ok.then_some(out)
    }

    unsafe fn remover(&self, guid: GUID) {
        self.io(IOCTL_REMOVE, Some((&guid as *const _ as _, std::mem::size_of::<GUID>() as u32)), None);
    }
}

impl Drop for Vda {
    fn drop(&mut self) {
        self.parar.store(true, Ordering::Relaxed);
        unsafe {
            let _ = CloseHandle(self.h);
        }
    }
}

/* ---------- telas do Windows ---------- */

fn texto(w: &[u16]) -> String {
    String::from_utf16_lossy(&w[..w.iter().position(|&c| c == 0).unwrap_or(w.len())])
}
fn largo(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Nome ("\\.\DISPLAYn") da tela que o driver acabou de criar, pelo alvo que ele devolveu.
unsafe fn nome_da_tela(saida: AddOut) -> Option<String> {
    let (mut np, mut nm) = (0u32, 0u32);
    if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm).is_err() {
        return None;
    }
    let mut caminhos = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
    let mut modos = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
    if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, caminhos.as_mut_ptr(), &mut nm, modos.as_mut_ptr(), None).is_err() {
        return None;
    }
    let mesmo = |a: LUID, b: LUID| a.LowPart == b.LowPart && a.HighPart == b.HighPart;
    let c = caminhos[..np as usize].iter().find(|c| c.targetInfo.id == saida.alvo && mesmo(c.targetInfo.adapterId, saida.adaptador))?;
    let mut nome = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
    nome.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
    nome.header.size = std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
    nome.header.adapterId = c.sourceInfo.adapterId;
    nome.header.id = c.sourceInfo.id;
    if DisplayConfigGetDeviceInfo(&mut nome.header) != 0 {
        return None;
    }
    Some(texto(&nome.viewGdiDeviceName))
}

unsafe fn modo_atual(nome: &str) -> Option<DEVMODEW> {
    let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
    EnumDisplaySettingsW(PCWSTR(largo(nome).as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm).as_bool().then_some(dm)
}

/// [x, y, largura, altura] da tela na área de trabalho virtual.
unsafe fn retangulo(nome: &str) -> Option<[i32; 4]> {
    let dm = modo_atual(nome)?;
    let p = dm.Anonymous1.Anonymous2.dmPosition;
    Some([p.x, p.y, dm.dmPelsWidth as i32, dm.dmPelsHeight as i32])
}

unsafe fn ajustar_modo(nome: &str, largura: u32, altura: u32, fps: u32) {
    let Some(mut dm) = modo_atual(nome) else { return };
    if dm.dmPelsWidth == largura && dm.dmPelsHeight == altura {
        return;
    }
    dm.dmPelsWidth = largura;
    dm.dmPelsHeight = altura;
    dm.dmDisplayFrequency = fps;
    dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
    let r = ChangeDisplaySettingsExW(PCWSTR(largo(nome).as_ptr()), Some(&dm), None, CDS_TYPE(0), None);
    if r != DISP_CHANGE_SUCCESSFUL {
        evento(json!({ "evento": "aviso", "mensagem": format!("não ajustei a tela virtual para {largura}x{altura} ({})", r.0) }));
    }
}

unsafe fn tela_principal() -> Option<String> {
    let mut i = 0;
    loop {
        let mut d = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        if !EnumDisplayDevicesW(PCWSTR::null(), i, &mut d, 0).as_bool() {
            return None;
        }
        i += 1;
        if d.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE != DISPLAY_DEVICE_STATE_FLAGS(0) {
            return Some(texto(&d.DeviceName));
        }
    }
}

/// Deixa a tela como principal: ela vai para (0, 0) e as outras andam junto, mantendo o arranjo (como o Apollo faz).
unsafe fn tornar_principal(nome: &str) -> bool {
    let Some(alvo) = modo_atual(nome) else { return false };
    let origem = alvo.Anonymous1.Anonymous2.dmPosition;
    let mut i = 0;
    loop {
        let mut d = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        if !EnumDisplayDevicesW(PCWSTR::null(), i, &mut d, 0).as_bool() {
            break;
        }
        i += 1;
        if d.StateFlags & DISPLAY_DEVICE_ACTIVE == DISPLAY_DEVICE_STATE_FLAGS(0) {
            continue;
        }
        let n = texto(&d.DeviceName);
        if n.eq_ignore_ascii_case(nome) {
            continue;
        }
        let Some(mut dm) = modo_atual(&n) else { continue };
        dm.Anonymous1.Anonymous2.dmPosition.x -= origem.x;
        dm.Anonymous1.Anonymous2.dmPosition.y -= origem.y;
        dm.dmFields = DM_POSITION;
        if ChangeDisplaySettingsExW(PCWSTR(largo(&n).as_ptr()), Some(&dm), None, CDS_UPDATEREGISTRY | CDS_NORESET, None) != DISP_CHANGE_SUCCESSFUL {
            return false;
        }
    }
    let mut dm = alvo;
    dm.Anonymous1.Anonymous2.dmPosition.x = 0;
    dm.Anonymous1.Anonymous2.dmPosition.y = 0;
    dm.dmFields = DM_POSITION;
    if ChangeDisplaySettingsExW(PCWSTR(largo(nome).as_ptr()), Some(&dm), None, CDS_UPDATEREGISTRY | CDS_NORESET | CDS_SET_PRIMARY, None) != DISP_CHANGE_SUCCESSFUL {
        return false;
    }
    ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) == DISP_CHANGE_SUCCESSFUL
}
