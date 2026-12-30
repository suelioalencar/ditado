//! Pílula na base da tela: janela em camadas que nunca recebe foco; um clique encerra o ditado.

use std::sync::OnceLock;

use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    DEFAULT_CHARSET, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetMonitorInfoW,
    GetTextExtentPoint32W, GetTextFaceW, HBITMAP, HDC, HFONT, MONITOR_DEFAULTTOPRIMARY,
    MONITORINFO, MonitorFromWindow, OUT_TT_PRECIS, SelectObject, SetBkMode, SetTextColor,
    TRANSPARENT, TextOutW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, HWND_TOPMOST, IDC_HAND, LoadCursorW, MA_NOACTIVATE,
    PostMessageW, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use windows::core::{PCWSTR, w};

pub enum View {
    /// Gravando; o texto parcial pode estar vazio.
    Listening(String),
    Transcribing,
    Message(String),
}

/// Superfície de 32 bits, de cima para baixo.
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    bits: *mut u32,
    width: i32,
    height: i32,
}

impl Surface {
    fn new(width: i32, height: i32) -> Option<Surface> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: cabeçalho válido; o DC e o bitmap são liberados no Drop.
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut bits = std::ptr::null_mut();
            match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bitmap) if !bits.is_null() => {
                    SelectObject(dc, bitmap.into());
                    Some(Surface {
                        dc,
                        bitmap,
                        bits: bits.cast(),
                        width,
                        height,
                    })
                }
                _ => {
                    let _ = DeleteDC(dc);
                    None
                }
            }
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: o DIB tem exatamente width*height pixels enquanto `self` vive.
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize) }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: objetos criados em `new`.
        unsafe {
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}

pub struct Overlay {
    hwnd: HWND,
    pub view: View,
    scale: f32,
    /// Área útil do monitor do destino.
    work: RECT,
    font: HFONT,
    level: f32,
    ticks: u32,
    pub visible: bool,
    /// Só microfone e ondas: o texto já aparece no campo do usuário.
    pub compact: bool,
}

/// Janela e mensagem que recebem o clique na pílula.
static CLICK: OnceLock<(isize, u32)> = OnceLock::new();

unsafe extern "system" fn wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONUP => {
            if let Some(&(owner, message)) = CLICK.get() {
                // SAFETY: publicar numa janela que talvez já não exista é inofensivo.
                unsafe {
                    let _ =
                        PostMessageW(Some(HWND(owner as *mut _)), message, WPARAM(0), LPARAM(0));
                }
            }
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: repasse padrão.
    unsafe { DefWindowProcW(h, msg, w, l) }
}

const BG: (u8, u8, u8) = (24, 25, 30);
const TEXT: (u8, u8, u8) = (242, 243, 246);
const DIM: (u8, u8, u8) = (150, 154, 166);
const RED: (u8, u8, u8) = (255, 92, 98);
const BLUE: (u8, u8, u8) = (108, 160, 255);

impl Overlay {
    pub fn new(instance: HINSTANCE, owner: HWND, on_click: u32) -> windows::core::Result<Overlay> {
        let _ = CLICK.set((owner.0 as isize, on_click));
        let class = w!("DitadoOverlay");
        // SAFETY: classe e janela com dados constantes.
        let hwnd = unsafe {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: instance,
                lpszClassName: class,
                hCursor: LoadCursorW(None, IDC_HAND)?,
                ..Default::default()
            });
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                class,
                w!("Ditado"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )?
        };
        Ok(Overlay {
            hwnd,
            view: View::Transcribing,
            scale: 1.0,
            work: RECT::default(),
            font: HFONT::default(),
            level: 0.0,
            ticks: 0,
            visible: false,
            compact: true,
        })
    }

    /// Posiciona no monitor de `target` e mostra.
    pub fn show(&mut self, target: Option<HWND>, view: View) {
        // SAFETY: consultas de monitor com estruturas inicializadas.
        unsafe {
            let monitor = MonitorFromWindow(target.unwrap_or_default(), MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(monitor, &mut info);
            self.work = info.rcWork;
            let (mut dx, mut dy) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let scale = dx as f32 / 96.0;
            if scale != self.scale || self.font.is_invalid() {
                self.scale = scale;
                self.set_font();
            }
        }
        self.view = view;
        self.level = 0.0;
        self.visible = true;
        self.draw(0.0);
        // SAFETY: nossa janela.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub fn hide(&mut self) {
        self.visible = false;
        // SAFETY: nossa janela.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    fn set_font(&mut self) {
        let height = -(15.5 * self.scale).round() as i32;
        let make = |face: PCWSTR| {
            // SAFETY: nome de fonte constante.
            unsafe {
                CreateFontW(
                    height,
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_TT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    0,
                    face,
                )
            }
        };
        // SAFETY: a fonte anterior é nossa e não está selecionada em nenhum DC vivo.
        unsafe {
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font.into());
            }
        }
        self.font = make(w!("Segoe UI Variable Text"));
        // O GDI substitui em silêncio uma fonte ausente; confere e usa a Segoe UI.
        if let Some(probe) = Surface::new(1, 1) {
            let mut face = [0u16; 64];
            // SAFETY: DC válido com a nossa fonte.
            let n = unsafe {
                SelectObject(probe.dc, self.font.into());
                GetTextFaceW(probe.dc, Some(&mut face))
            };
            if !String::from_utf16_lossy(&face[..n.max(0) as usize])
                .starts_with("Segoe UI Variable")
            {
                drop(probe);
                // SAFETY: como acima.
                unsafe {
                    let _ = DeleteObject(self.font.into());
                }
                self.font = make(w!("Segoe UI"));
            }
        }
    }

    /// Quadro da animação; `rms` é o nível atual do microfone.
    pub fn tick(&mut self, rms: f32) {
        self.ticks = self.ticks.wrapping_add(1);
        self.draw(rms);
    }

    fn px(&self, v: f32) -> f32 {
        v * self.scale
    }

    fn small(&self) -> bool {
        self.compact && !matches!(self.view, View::Message(_))
    }

    fn draw(&mut self, rms: f32) {
        let Some(surface) = self.render(rms) else {
            return;
        };
        self.present(&surface);
    }

    fn render(&mut self, rms: f32) -> Option<Surface> {
        let db = 20.0 * rms.max(1e-6).log10();
        let target = ((db + 55.0) / 40.0).clamp(0.0, 1.0);
        self.level += (target - self.level) * if target > self.level { 0.6 } else { 0.18 };

        let measure = Surface::new(1, 1)?;
        // SAFETY: DC válido com a nossa fonte.
        unsafe {
            SelectObject(measure.dc, self.font.into());
        }
        let width_of = |s: &str| {
            let units: Vec<u16> = s.encode_utf16().collect();
            let mut size = SIZE::default();
            // SAFETY: DC válido.
            unsafe {
                let _ = GetTextExtentPoint32W(measure.dc, &units, &mut size);
            }
            size.cx as f32
        };

        let margin = self.px(16.0).ceil();
        let small = self.small();
        let height = self.px(if small { 36.0 } else { 52.0 }).round();
        let icon = self.px(62.0).round(); // onde o texto começa
        let pad = self.px(22.0).round();
        let max = (self.work.right - self.work.left) as f32 - 2.0 * margin;
        let (text, color, width) = match &self.view {
            _ if small => (String::new(), TEXT, self.px(86.0)),
            View::Listening(t) if t.is_empty() => ("Ouvindo…".to_string(), DIM, self.px(470.0)),
            View::Listening(t) => (t.clone(), TEXT, self.px(470.0)),
            View::Transcribing => (
                "Transcrevendo…".to_string(),
                TEXT,
                icon + width_of("Transcrevendo…") + pad,
            ),
            View::Message(m) => (m.clone(), TEXT, icon + width_of(m) + pad),
        };
        let width = width.round().min(max);
        let room = width - icon - pad;
        // Mantém as palavras mais novas.
        let text = tail(&text, |s| width_of(s) <= room);

        let (w, h) = (
            (width + 2.0 * margin) as i32,
            (height + 2.0 * margin) as i32,
        );
        let (mut surface, mut mask) = (Surface::new(w, h)?, Surface::new(w, h)?);
        // Texto branco sobre preto: o brilho de cada pixel é a cobertura antisserrilhada.
        let units: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: DC válido; GdiFlush antes de ler os pixels.
        unsafe {
            SelectObject(mask.dc, self.font.into());
            SetBkMode(mask.dc, TRANSPARENT);
            SetTextColor(mask.dc, COLORREF(0x00FF_FFFF));
            let mut size = SIZE::default();
            let _ = GetTextExtentPoint32W(mask.dc, &units, &mut size);
            let y = margin as i32 + (height as i32 - size.cy) / 2 - self.px(1.0) as i32;
            let _ = TextOutW(mask.dc, (margin + icon) as i32, y, &units);
            let _ = GdiFlush();
        }

        let shapes = self.shapes(margin, height);
        let (cx, cy) = (margin + width / 2.0, margin + height / 2.0);
        let coverage = mask.pixels();
        for (i, out) in surface.pixels().iter_mut().enumerate() {
            let x = (i as i32 % w) as f32 + 0.5;
            let y = (i as i32 / w) as f32 + 0.5;
            let d = round_box(x - cx, y - cy, width / 2.0, height / 2.0, height / 2.0);
            // sombra suave, um pouco abaixo
            let ds = round_box(
                x - cx,
                y - cy - self.px(3.0),
                width / 2.0,
                height / 2.0,
                height / 2.0,
            );
            let fade = (1.0 - ds.max(0.0) / self.px(12.0)).clamp(0.0, 1.0);
            let shadow = 0.32 * fade * fade;
            let inside = (0.5 - d).clamp(0.0, 1.0);
            let mut px = Premultiplied::default();
            px.over((0, 0, 0), shadow * (1.0 - inside));
            px.over(BG, 0.96 * inside);
            // contorno de 1 px
            let ring = (1.0 - (d + self.px(0.5)).abs() / self.px(0.9)).clamp(0.0, 1.0);
            px.over((255, 255, 255), 0.11 * ring * inside);
            for &(sx, sy, hw, hh, c, a) in &shapes {
                let d = round_box(x - sx, y - sy, hw, hh, hw.min(hh));
                px.over(c, a * (0.5 - d).clamp(0.0, 1.0));
            }
            if small {
                let m = self.microphone(x - margin - self.px(22.0), y - cy);
                px.over(TEXT, m);
            }
            let t = (coverage[i] & 0xFF) as f32 / 255.0;
            px.over(color, t * inside);
            *out = px.pack();
        }
        Some(surface)
    }

    /// Cobertura do ícone de microfone, com a origem no centro dele.
    fn microphone(&self, x: f32, y: f32) -> f32 {
        let p = |v: f32| self.px(v);
        let fill = |d: f32| (0.5 - d).clamp(0.0, 1.0);
        let body = round_box(x, y + p(2.6), p(2.9), p(5.4), p(2.9));
        // suporte em U: meia circunferência com pontas retas
        let (cy, r, half) = (y - p(0.4), p(5.4), p(0.75));
        let cradle = if cy >= 0.0 {
            (x.hypot(cy) - r).abs() - half
        } else {
            ((x.abs() - r).abs() - half).max(-cy - p(1.2))
        };
        let stem = round_box(x, y - p(7.0), half, p(1.6), half);
        let base = round_box(x, y - p(8.6), p(3.0), half, half);
        fill(body).max(fill(cradle)).max(fill(stem)).max(fill(base))
    }

    fn present(&self, surface: &Surface) {
        let (w, h) = (surface.width, surface.height);
        let margin = self.px(16.0).ceil();
        let position = POINT {
            x: self.work.left + ((self.work.right - self.work.left) - w) / 2,
            y: self.work.bottom - h - (self.px(20.0) - margin / 2.0) as i32,
        };
        let size = SIZE { cx: w, cy: h };
        let source = POINT::default();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: nossa janela em camadas e superfície viva durante a chamada.
        unsafe {
            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&position),
                Some(&size),
                Some(surface.dc),
                Some(&source),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }

    /// Indicador à esquerda: (centro x, centro y, meia largura, meia altura, cor, opacidade).
    fn shapes(&self, margin: f32, height: f32) -> Vec<Shape> {
        let cy = margin + height / 2.0;
        let small = self.small();
        let left = margin + self.px(if small { 40.0 } else { 22.0 });
        let reach = if small { 8.5 } else { 11.0 };
        let t = self.ticks as f32 * 0.033;
        match self.view {
            View::Listening(_) => [0.45, 0.75, 1.0, 0.7, 0.5]
                .iter()
                .enumerate()
                .map(|(i, &weight)| {
                    let wobble = 0.8 + 0.2 * (t * 11.0 + i as f32 * 1.7).sin();
                    let half = self.px(2.0 + reach * self.level * weight * wobble);
                    (
                        left + self.px(i as f32 * 6.5),
                        cy,
                        self.px(1.8),
                        half.max(self.px(1.8)),
                        RED,
                        1.0,
                    )
                })
                .collect(),
            View::Transcribing => (0..3)
                .map(|i| {
                    let a = 0.35 + 0.65 * (0.5 + 0.5 * (t * 7.0 - i as f32 * 1.2).sin());
                    (
                        left + self.px(3.0 + i as f32 * 10.0),
                        cy,
                        self.px(3.2),
                        self.px(3.2),
                        BLUE,
                        a,
                    )
                })
                .collect(),
            View::Message(_) => vec![(
                left + self.px(13.0),
                cy,
                self.px(5.0),
                self.px(5.0),
                BLUE,
                1.0,
            )],
        }
    }
}

type Shape = (f32, f32, f32, f32, (u8, u8, u8), f32);

/// Distância com sinal até um retângulo de cantos redondos centrado na origem.
fn round_box(x: f32, y: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = x.abs() - hw + r;
    let qy = y.abs() - hh + r;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

#[derive(Default)]
struct Premultiplied {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

impl Premultiplied {
    fn over(&mut self, c: (u8, u8, u8), alpha: f32) {
        if alpha <= 0.0 {
            return;
        }
        let k = 1.0 - alpha;
        self.r = f32::from(c.0) * alpha + self.r * k;
        self.g = f32::from(c.1) * alpha + self.g * k;
        self.b = f32::from(c.2) * alpha + self.b * k;
        self.a = 255.0 * alpha + self.a * k;
    }

    fn pack(&self) -> u32 {
        let c = |v: f32| v.round().clamp(0.0, 255.0) as u32;
        c(self.a) << 24 | c(self.r) << 16 | c(self.g) << 8 | c(self.b)
    }
}

/// O maior final de `text` que cabe, começando numa palavra inteira, com "…" na frente.
pub fn tail(text: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(text) {
        return text.to_string();
    }
    for (i, _) in text.match_indices(' ') {
        let s = format!("…{}", &text[i + 1..]);
        if fits(&s) {
            return s;
        }
    }
    // uma palavra só, grande demais
    text.char_indices()
        .map(|(i, _)| format!("…{}", &text[i..]))
        .find(|s| fits(s))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Com DITADO_TEST_IMG, grava a pílula em BMP para conferência, sem abrir janela.
    #[test]
    fn compact_pill_has_no_text() {
        let mut o = Overlay {
            hwnd: HWND::default(),
            view: View::Listening("texto que não deve aparecer".into()),
            scale: 2.0,
            work: RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            font: HFONT::default(),
            level: 0.0,
            ticks: 5,
            visible: false,
            compact: true,
        };
        o.set_font();
        for (name, rms, transcribing) in [
            ("fala", 0.12, false),
            ("quieto", 0.0, false),
            ("fim", 0.0, true),
        ] {
            if transcribing {
                o.view = View::Transcribing;
            }
            o.level = 0.0;
            for _ in 0..12 {
                o.render(rms);
            }
            let mut s = o.render(rms).unwrap();
            assert_eq!(s.width, (86 + 32) * 2);
            let (w, h) = (s.width, s.height);
            if let Some(dir) = std::env::var_os("DITADO_TEST_IMG") {
                let mut f = b"BM".to_vec();
                for v in [54 + w * h * 4, 0, 54, 40, w, -h] {
                    f.extend(v.to_le_bytes());
                }
                f.extend([1, 0, 32, 0]);
                f.extend([0; 24]);
                for p in s.pixels() {
                    // sobre cinza médio, para enxergar a sombra
                    let a = 255 - (*p >> 24);
                    for shift in [0, 8, 16] {
                        f.push((((*p >> shift) & 255) + 90 * a / 255) as u8);
                    }
                    f.push(255);
                }
                std::fs::write(std::path::Path::new(&dir).join(format!("{name}.bmp")), f).unwrap();
            }
        }
    }

    #[test]
    fn tail_keeps_newest_words() {
        let fits = |n: usize| move |s: &str| s.chars().count() <= n;
        assert_eq!(tail("um dois três", fits(20)), "um dois três");
        assert_eq!(tail("um dois três quatro", fits(12)), "…três quatro");
        assert_eq!(tail("inconstitucional", fits(6)), "…ional");
    }
}
