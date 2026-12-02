// Captura no X11: XShm (GetImage direto para memória compartilhada) da raiz recortada no monitor, ou da janela
// redirecionada pelo Composite (assim ela sai inteira mesmo coberta). O x11rb fala o protocolo pelo socket: nenhuma
// libX11 é necessária. Dois segmentos se revezam para saber, sem cópia extra, se a imagem mudou.
use crate::puro::{escolher_tela, Monitor, Retangulo};
use laele_comum::Fonte;
use x11rb::connection::Connection;
use x11rb::protocol::composite::{ConnectionExt as _, Redirect};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::shm::ConnectionExt as _;
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, ImageOrder};
use x11rb::rust_connection::RustConnection;

#[derive(Clone, Copy, PartialEq)]
enum Alvo {
    Tela(Retangulo),
    Janela(u32),
}

pub enum Pegou<'a> {
    /// Imagem nova BGRX: dados, largura, altura (passo = largura * 4).
    Nova(&'a [u8], usize, usize),
    /// Igual à anterior ou não deu para pegar agora (janela minimizada): repete o último quadro.
    Igual,
    /// A janela não existe mais.
    Sumiu,
}

struct Segmento {
    xid: u32,
    ptr: *mut u8,
    tam: usize,
}

pub struct X11 {
    conn: RustConnection,
    raiz: u32,
    raiz_ret: Retangulo,
    composite: bool,
    alvo: Option<Alvo>,
    seg: [Option<Segmento>; 2],
    atual: usize,
    ultima: Option<(usize, usize)>, // tamanho da imagem que está em seg[atual]
}

impl X11 {
    /// Conecta no $DISPLAY. Erro = motivo para o "indisponivel".
    pub fn conectar() -> Result<X11, String> {
        let (conn, n) = x11rb::connect(None).map_err(|e| format!("sem X11: {e}"))?;
        let setup = conn.setup();
        let tela = &setup.roots[n];
        let formato = setup.pixmap_formats.iter().find(|f| f.depth == tela.root_depth);
        let visual = tela.allowed_depths.iter().flat_map(|d| &d.visuals).find(|v| v.visual_id == tela.root_visual);
        // Só o formato de quase todo PC: 24/32 bits, 4 bytes por pixel, BGRX na memória.
        let bgrx = setup.image_byte_order == ImageOrder::LSB_FIRST
            && formato.is_some_and(|f| f.bits_per_pixel == 32)
            && visual.is_some_and(|v| v.red_mask == 0xff0000 && v.green_mask == 0xff00 && v.blue_mask == 0xff);
        if !bgrx {
            return Err(format!("formato de tela X11 não suportado (profundidade {})", tela.root_depth));
        }
        let raiz = tela.root;
        let raiz_ret = Retangulo { x: 0, y: 0, w: tela.width_in_pixels as u32, h: tela.height_in_pixels as u32 };
        let shm = conn.shm_query_version().ok().and_then(|c| c.reply().ok());
        if shm.is_none() {
            return Err("X11 sem a extensão MIT-SHM".into());
        }
        let composite = conn.composite_query_version(0, 4).ok().and_then(|c| c.reply().ok()).is_some();
        Ok(X11 { conn, raiz, raiz_ret, composite, alvo: None, seg: [None, None], atual: 0, ultima: None })
    }

    /// Escolhe a fonte do desktopCapturer ("screen:<átomo do monitor>:0" ou "window:<XID>:0").
    pub fn escolher(&mut self, fonte: &Fonte) -> Result<(), String> {
        let alvo = if fonte.e_janela() {
            let xid = fonte.numero().and_then(|n| u32::try_from(n).ok()).ok_or("id de janela inválido")?;
            self.conn.get_geometry(xid).ok().and_then(|c| c.reply().ok()).ok_or("a janela não existe")?;
            Alvo::Janela(xid)
        } else {
            let monitores: Vec<Monitor> = match self.conn.randr_get_monitors(self.raiz, true).ok().and_then(|c| c.reply().ok()) {
                Some(r) => r
                    .monitors
                    .iter()
                    .map(|m| Monitor { nome: m.name, r: Retangulo { x: m.x as i32, y: m.y as i32, w: m.width as u32, h: m.height as u32 } })
                    .collect(),
                None => Vec::new(),
            };
            Alvo::Tela(escolher_tela(fonte.numero(), fonte.limites.as_ref(), &monitores, self.raiz_ret).ok_or("tela não encontrada")?)
        };
        if self.alvo != Some(alvo) {
            if let Some(Alvo::Janela(velha)) = self.alvo {
                let _ = self.conn.composite_unredirect_window(velha, Redirect::AUTOMATIC).map(|c| c.ignore_error());
            }
            if let (Alvo::Janela(xid), true) = (alvo, self.composite) {
                // Automático convive com o compositor; sem compositor, o servidor passa a guardar a janela à parte.
                let _ = self.conn.composite_redirect_window(xid, Redirect::AUTOMATIC).map(|c| c.ignore_error());
            }
        }
        self.alvo = Some(alvo);
        self.ultima = None;
        Ok(())
    }

    /// Tamanho atual da fonte (para o `caber`).
    pub fn tamanho(&self) -> Option<(u32, u32)> {
        match self.alvo? {
            Alvo::Tela(r) => Some((r.w, r.h)),
            Alvo::Janela(xid) => {
                let g = self.conn.get_geometry(xid).ok()?.reply().ok()?;
                Some((g.width as u32, g.height as u32))
            }
        }
    }

    pub fn pegar(&mut self) -> Pegou<'_> {
        let (drawable, x, y, w, h) = match self.alvo {
            None => return Pegou::Igual,
            Some(Alvo::Tela(r)) => (self.raiz, r.x, r.y, r.w, r.h),
            Some(Alvo::Janela(xid)) => match self.conn.get_geometry(xid).ok().and_then(|c| c.reply().ok()) {
                None => return Pegou::Sumiu,
                Some(g) => (xid, 0, 0, g.width as u32, g.height as u32),
            },
        };
        let (wu, hu) = (w as usize, h as usize);
        let tam = wu * hu * 4;
        if tam == 0 {
            return Pegou::Igual;
        }
        let i = 1 - self.atual;
        if !self.seg[i].as_ref().is_some_and(|s| s.tam >= tam) {
            if let Some(s) = self.seg[i].take() {
                self.soltar(s);
            }
            match self.criar_segmento(tam) {
                Ok(s) => self.seg[i] = Some(s),
                Err(e) => {
                    eprintln!("laele-captura-linux: memória compartilhada: {e}");
                    return Pegou::Igual;
                }
            }
        }
        let s = self.seg[i].as_ref().unwrap();
        let pegou = self
            .conn
            .shm_get_image(drawable, x as i16, y as i16, w as u16, h as u16, !0, ImageFormat::Z_PIXMAP.into(), s.xid, 0)
            .ok()
            .and_then(|c| c.reply().ok());
        if pegou.is_none() {
            return Pegou::Igual; // janela minimizada ou fora da tela: segue com o último quadro
        }
        // SAFETY: o segmento tem `s.tam >= tam` bytes e o servidor já terminou de escrever (a resposta chegou).
        let nova = unsafe { std::slice::from_raw_parts(s.ptr, tam) };
        if self.ultima == Some((wu, hu)) {
            let velha = self.seg[self.atual].as_ref().unwrap();
            if unsafe { std::slice::from_raw_parts(velha.ptr, tam) } == nova {
                return Pegou::Igual;
            }
        }
        self.atual = i;
        self.ultima = Some((wu, hu));
        Pegou::Nova(nova, wu, hu)
    }

    fn criar_segmento(&self, tam: usize) -> Result<Segmento, String> {
        // SAFETY: SysV shm comum; o segmento é marcado para remoção logo que o servidor o anexa (some com o processo).
        unsafe {
            let id = libc::shmget(libc::IPC_PRIVATE, tam, libc::IPC_CREAT | 0o600);
            if id < 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let ptr = libc::shmat(id, std::ptr::null(), 0);
            let falhou = |e: String| {
                libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
                Err(e)
            };
            if ptr as isize == -1 {
                return falhou(std::io::Error::last_os_error().to_string());
            }
            let xid = match self.conn.generate_id() {
                Ok(x) => x,
                Err(e) => {
                    libc::shmdt(ptr);
                    return falhou(e.to_string());
                }
            };
            let anexou = self.conn.shm_attach(xid, id as u32, false).map_err(|e| e.to_string()).and_then(|c| c.check().map_err(|e| e.to_string()));
            libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
            if let Err(e) = anexou {
                libc::shmdt(ptr);
                return Err(e);
            }
            Ok(Segmento { xid, ptr: ptr as *mut u8, tam })
        }
    }

    fn soltar(&self, s: Segmento) {
        let _ = self.conn.shm_detach(s.xid).map(|c| c.ignore_error());
        unsafe { libc::shmdt(s.ptr as *const _) };
    }
}

impl Drop for X11 {
    fn drop(&mut self) {
        for s in self.seg.iter_mut().filter_map(Option::take).collect::<Vec<_>>() {
            self.soltar(s);
        }
        let _ = self.conn.flush();
    }
}
