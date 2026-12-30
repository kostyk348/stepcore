//! WordCraft as a StepCore step-core module (issue #7, ADR 0005).
//!
//! Takes the real WordCraft engine (`wordcraft-docx` -> `wordcraft-layout` ->
//! `wordcraft-render`, the same crates the desktop app uses) and turns it into
//! a portable `wasm32` module with the StepCore ABI: no imports, no host
//! besides `GFX` + the sandboxed `FS`, `step()` driven, effects out.
//!
//! Protocol (all little-endian):
//!   BOOT -> EFF_GFX_SIZE(req 1)
//!   IN_IO_OK(vw,vh) -> frame "Loading doc.docx..." -> EFF_FS_READ chunks (60 KB)
//!   doc complete -> frame "Rendering page..." -> layout -> render_page ->
//!     tile uploads (EFF_GFX_CREATE_TEXTURE, <= 800 KB each, one per step,
//!     handles 1..=tiles)
//!   last IN_IO_OK(tile) -> EFF_GFX_FRAME[CLEAR, SPRITE tiles, top bar with
//!     Prev/Next/Quit buttons, status bar, PRESENT] + LOG
//!   IN_KEY: n/right next, p/left previous, q/esc exit.
//!   IN_POINTER (kind 5): hover repaint, click buttons, wheel = page.
//!
//! State (22 bytes): stage u8, pad, page u16, pages u16, vw u16, vh u16,
//! pgw u16, pgh u16, tiles u16, tile_i u16, px i16, py i16. Everything else
//! (doc bytes, pixels) is session memory.

use std::sync::Mutex;

const IN_CAP: usize = 65536;
const STATE_CAP: usize = 65536;
const CHUNK: u32 = 60000;

static mut IN_BUF: [u8; IN_CAP] = [0; IN_CAP];
static mut STATE_BUF: [u8; STATE_CAP] = [0; STATE_CAP];
static mut RESULT: [u32; 4] = [0; 4];

struct Mem {
    eff: Vec<u8>,
    eff_n: u32,
    doc: Vec<u8>,
    rd_off: u64,
    next_req: u64,
    pix: Vec<u8>,
}

static MEM: Mutex<Mem> = Mutex::new(Mem { eff: Vec::new(), eff_n: 0, doc: Vec::new(), rd_off: 0, next_req: 2, pix: Vec::new() });

#[derive(Clone, Copy, Default)]
struct St {
    stage: u8,
    page: u16,
    pages: u16,
    vw: u16,
    vh: u16,
    pgw: u16,
    pgh: u16,
    tiles: u16,
    tile_i: u16,
    px: i16,
    py: i16,
}

const ST_WAIT_SIZE: u8 = 1;
const ST_WAIT_READ: u8 = 2;
const ST_WAIT_TEX: u8 = 3;
const ST_SHOW: u8 = 4;

impl St {
    fn load(b: &[u8]) -> St {
        let g = |i: usize| -> u16 {
            if i + 2 <= b.len() { u16::from_le_bytes([b[i], b[i + 1]]) } else { 0 }
        };
        St { stage: b.first().copied().unwrap_or(0), page: g(2), pages: g(4), vw: g(6), vh: g(8), pgw: g(10), pgh: g(12), tiles: g(14), tile_i: g(16), px: g(18) as i16, py: g(20) as i16 }
    }
    fn save(&self, out: &mut Vec<u8>) {
        out.clear();
        out.push(self.stage);
        out.push(0);
        out.extend_from_slice(&self.page.to_le_bytes());
        out.extend_from_slice(&self.pages.to_le_bytes());
        out.extend_from_slice(&self.vw.to_le_bytes());
        out.extend_from_slice(&self.vh.to_le_bytes());
        out.extend_from_slice(&self.pgw.to_le_bytes());
        out.extend_from_slice(&self.pgh.to_le_bytes());
        out.extend_from_slice(&self.tiles.to_le_bytes());
        out.extend_from_slice(&self.tile_i.to_le_bytes());
        out.extend_from_slice(&self.px.to_le_bytes());
        out.extend_from_slice(&self.py.to_le_bytes());
    }
}

impl Mem {
    fn begin(&mut self) {
        self.eff.clear();
        self.eff.extend_from_slice(&0u32.to_le_bytes());
        self.eff_n = 0;
    }
    fn frame(&mut self, kind: u16, req: u64, payload: &[u8]) {
        self.eff.extend_from_slice(&kind.to_le_bytes());
        self.eff.extend_from_slice(&0u16.to_le_bytes());
        self.eff.extend_from_slice(&req.to_le_bytes());
        self.eff.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        self.eff.extend_from_slice(payload);
        self.eff_n += 1;
    }
    fn log(&mut self, level: u8, msg: &str) {
        let mut p = Vec::with_capacity(1 + msg.len());
        p.push(level);
        p.extend_from_slice(msg.as_bytes());
        self.frame(1, 0, &p);
    }
    fn req(&mut self) -> u64 {
        let r = self.next_req;
        self.next_req += 1;
        r
    }
    fn fs_read(&mut self, req: u64, path: &str, off: u64, len: u32) {
        let mut p = Vec::with_capacity(2 + path.len() + 12);
        p.extend_from_slice(&(path.len() as u16).to_le_bytes());
        p.extend_from_slice(path.as_bytes());
        p.extend_from_slice(&off.to_le_bytes());
        p.extend_from_slice(&len.to_le_bytes());
        self.frame(2, req, &p);
    }
    fn gfx_size(&mut self, req: u64) {
        self.frame(20, req, &[]);
    }
    fn exit(&mut self, code: i32) {
        self.frame(11, 0, &code.to_le_bytes());
    }
    fn finish(&mut self) -> (usize, usize) {
        let n = self.eff_n;
        self.eff[0..4].copy_from_slice(&n.to_le_bytes());
        (self.eff.len(), n as usize)
    }
}

// ---- interface chrome (gfx2d RECT/TEXT, built-in 8x16 ASCII font) --------

const TOP_H: i32 = 36;
const BOT_H: i32 = 24;
const BTN_H: i32 = 24;
const BTN_Y: i32 = 6;
const GAP: i32 = 8;
const MARGIN: i32 = 12;
const COL_DESK: [u8; 4] = [36, 38, 46, 255];
const COL_BAR: u32 = 0xFF2A1E18; // rgb(24, 30, 42)
const COL_BTN: u32 = 0xFF684E3E; // rgb(62, 78, 104)
const COL_BTN_HOV: u32 = 0xFF967056; // rgb(86, 112, 150)
const COL_TEXT: u32 = 0xFFFF_FFFF;
const COL_DIM: u32 = 0xFFD6C8BE; // rgb(190, 200, 214)

/// gfx2d frame builder: `[count][op u16, flags u16, len u32, payload]...`.
struct Cmds {
    buf: Vec<u8>,
    n: u32,
}

impl Cmds {
    fn new() -> Cmds {
        let mut buf = Vec::with_capacity(1024);
        buf.extend_from_slice(&0u32.to_le_bytes());
        Cmds { buf, n: 0 }
    }
    fn push(&mut self, op: u16, flags: u16, p: &[u8]) {
        self.buf.extend_from_slice(&op.to_le_bytes());
        self.buf.extend_from_slice(&flags.to_le_bytes());
        self.buf.extend_from_slice(&(p.len() as u32).to_le_bytes());
        self.buf.extend_from_slice(p);
        self.n += 1;
    }
    fn clear(&mut self, c: [u8; 4]) {
        self.push(1, 0, &c);
    }
    fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        let mut p = [0u8; 20];
        p[0..4].copy_from_slice(&x.to_le_bytes());
        p[4..8].copy_from_slice(&y.to_le_bytes());
        p[8..12].copy_from_slice(&w.to_le_bytes());
        p[12..16].copy_from_slice(&h.to_le_bytes());
        p[16..20].copy_from_slice(&color.to_le_bytes());
        self.push(2, 0, &p);
    }
    fn text(&mut self, x: i32, y: i32, color: u32, scale: i32, s: &str) {
        let mut p = Vec::with_capacity(20 + s.len());
        p.extend_from_slice(&x.to_le_bytes());
        p.extend_from_slice(&y.to_le_bytes());
        p.extend_from_slice(&color.to_le_bytes());
        p.extend_from_slice(&scale.to_le_bytes());
        p.extend_from_slice(&(s.len() as u32).to_le_bytes());
        p.extend_from_slice(s.as_bytes());
        self.push(4, 0, &p);
    }
    fn sprite(&mut self, tex: u32, sx: i32, sy: i32, sw: i32, sh: i32, dx: i32, dy: i32, dw: i32, dh: i32) {
        let mut p = [0u8; 44];
        p[0..4].copy_from_slice(&tex.to_le_bytes());
        for (i, v) in [sx, sy, sw, sh, dx, dy, dw, dh].iter().enumerate() {
            p[4 + i * 4..8 + i * 4].copy_from_slice(&v.to_le_bytes());
        }
        p[36..40].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        p[40..44].copy_from_slice(&0u32.to_le_bytes());
        self.push(3, 0, &p);
    }
    fn present(&mut self) {
        self.push(5, 0, &[]);
    }
    fn finish(mut self) -> Vec<u8> {
        self.buf[0..4].copy_from_slice(&self.n.to_le_bytes());
        self.buf
    }
}

/// (Prev, Next, Quit) rectangles in the top bar for a given viewport width.
fn btn_rects(vw: u16) -> [(i32, i32, i32, i32); 3] {
    let qx = vw as i32 - MARGIN - 60;
    let nx = qx - GAP - 84;
    let px = nx - GAP - 84;
    [(px, BTN_Y, 84, BTN_H), (nx, BTN_Y, 84, BTN_H), (qx, BTN_Y, 60, BTN_H)]
}

fn hit(r: (i32, i32, i32, i32), x: i32, y: i32) -> bool {
    x >= r.0 && y >= r.1 && x < r.0 + r.2 && y < r.1 + r.3
}

/// Top-left corner of the page inside the window.
fn page_pos(ss: &St) -> (i32, i32) {
    let x = (ss.vw as i32 - ss.pgw as i32).max(0) / 2;
    let y = TOP_H + (ss.vh as i32 - TOP_H - BOT_H - ss.pgh as i32).max(0) / 2;
    (x, y)
}

/// One full frame: desk, page tiles, top bar (title + buttons), status bar.
/// `mode`: 0 = "Loading doc.docx...", 1 = page, 2 = "Rendering page...".
fn show_frame(m: &mut Mem, ss: &St, mode: u8) {
    let (vw, vh) = (ss.vw as i32, ss.vh as i32);
    let mut c = Cmds::new();
    c.clear(COL_DESK);
    let status: String;
    if mode == 1 && ss.tiles > 0 && ss.pgw > 0 && ss.pgh > 0 {
        let (x, y) = page_pos(ss);
        let bh = band_h(ss.pgw);
        for i in 0..ss.tiles {
            let y0 = (i as i32) * (bh as i32);
            let rows = (ss.pgh as i32 - y0).min(bh as i32);
            if rows <= 0 {
                break;
            }
            c.sprite(1 + i as u32, 0, 0, ss.pgw as i32, rows, x, y + y0, ss.pgw as i32, rows);
        }
        status = format!(
            "Page {} of {}   {}x{}   n/p, buttons or wheel: page   q: quit",
            ss.page + 1,
            ss.pages,
            ss.pgw,
            ss.pgh
        );
    } else {
        let msg = if mode == 2 { "Rendering page..." } else { "Loading doc.docx..." };
        let w = msg.len() as i32 * 8;
        c.text((vw - w).max(0) / 2, TOP_H + (vh - TOP_H - BOT_H).max(0) / 2 - 8, COL_DIM, 1, msg);
        status = format!("WordCraft engine on StepCore   viewport {}x{}", ss.vw, ss.vh);
    }
    if vw >= 220 && vh >= 110 {
        c.rect(0, 0, vw, TOP_H, COL_BAR);
        c.text(MARGIN, 10, COL_TEXT, 1, "WordCraft");
        let btns = btn_rects(ss.vw);
        let labels = ["< Prev", "Next >", "Quit"];
        for (r, lab) in btns.iter().zip(labels.iter()) {
            let hov = hit(*r, ss.px as i32, ss.py as i32);
            c.rect(r.0, r.1, r.2, r.3, if hov { COL_BTN_HOV } else { COL_BTN });
            c.text(r.0 + (r.2 - lab.len() as i32 * 8) / 2, r.1 + 4, COL_TEXT, 1, lab);
        }
        c.rect(0, vh - BOT_H, vw, BOT_H, COL_BAR);
        c.text(MARGIN, vh - BOT_H + 4, COL_DIM, 1, &status);
    }
    c.present();
    m.frame(15, 0, &c.finish());
}

fn go_page(m: &mut Mem, ss: &mut St, delta: i32) -> Result<(), String> {
    let t = ss.page as i32 + delta;
    if t >= 0 && t < ss.pages as i32 {
        start_render(m, ss, t as usize)?;
    } else {
        show_frame(m, ss, 1);
    }
    Ok(())
}

// --- no JS, no imports ----------------------------------------------------
// WordCraft's web build pulls wasm-bindgen/js-sys on wasm32 (layout's browser
// clock in `pass.rs`; `getrandom` via craft-offcrypto and zip). A StepCore
// module must import NOTHING, so the build script patches those three spots
// out: pass.rs returns a fixed 0.0, and `[patch.crates-io]` replaces
// getrandom 0.3.4 / 0.4.3 with the deterministic shims in `shims/`. With the
// JS crates gone from the graph the module links with zero imports (verified
// by tools/wasm_scan.py / conformance).

/// Texture rows per tile: keep each `CREATE_TEXTURE` payload (w*rows*4) <= 800 KiB,
/// so the tile + its header + the LOG stay inside the 1 MiB effect stream.
fn band_h(pgw: u16) -> u16 {
    (800_000 / 4 / pgw.max(1) as u32).clamp(1, 2048) as u16
}

/// Emit the next `CREATE_TEXTURE` tile of the page currently in `m.pix`.
fn emit_tile(m: &mut Mem, ss: &St) {
    let bh = band_h(ss.pgw);
    let w = ss.pgw as usize;
    let y0 = (ss.tile_i as usize) * (bh as usize);
    let rows = (ss.pgh as usize).saturating_sub(y0).min(bh as usize);
    let a = y0 * w * 4;
    let b = (y0 + rows) * w * 4;
    let n = if rows > 0 && b <= m.pix.len() { b - a } else { 0 };
    let req = m.req();
    let mut p = Vec::with_capacity(12 + n);
    p.extend_from_slice(&(1 + ss.tile_i as u32).to_le_bytes());
    p.extend_from_slice(&ss.pgw.to_le_bytes());
    p.extend_from_slice(&(rows as u16).to_le_bytes());
    p.push(1); // RGBA8
    p.extend_from_slice(&[0, 0, 0]);
    if n > 0 {
        p.extend_from_slice(&m.pix[a..b]);
    }
    m.frame(18, req, &p);
}

fn start_read(m: &mut Mem, ss: &mut St) {
    m.doc.clear();
    m.rd_off = 0;
    let r = m.req();
    m.fs_read(r, "doc.docx", 0, CHUNK);
    ss.stage = ST_WAIT_READ;
}

fn start_render(m: &mut Mem, ss: &mut St, want_page: usize) -> Result<(), String> {
    show_frame(m, ss, 2);
    let doc = wordcraft_docx::read(&m.doc).map_err(|e| format!("docx: {e}"))?;
    let lo = wordcraft_layout::LayoutOptions::default();
    let mut cache = wordcraft_layout::LayoutCache::new();
    let laid = wordcraft_layout::layout(&doc, &mut cache, &lo);
    let n = laid.pages.len();
    if n == 0 {
        return Err("layout: no pages".into());
    }
    let pi = want_page.min(n - 1);
    let pg = &laid.pages[pi];
    let (pw, ph) = (pg.w.max(1.0), pg.h.max(1.0));
    let avail_w = (ss.vw as f32 - 2.0 * MARGIN as f32).max(64.0);
    let avail_h = (ss.vh as f32 - TOP_H as f32 - BOT_H as f32 - 2.0 * MARGIN as f32).max(64.0);
    let mut scale = (avail_w / pw).min(avail_h / ph);
    // Keep the whole page raster bounded (memory + time); the page is sent in
    // horizontal tiles, one CREATE_TEXTURE per step (each <= 800 KiB).
    let max_px = 1_200_000.0f32;
    scale = scale.min((max_px / (pw * ph)).sqrt());
    let ro = wordcraft_render::RenderOptions::default();
    let img = wordcraft_render::render_page(&doc, pg, scale, &ro);
    if img.pixels.is_empty() || img.width == 0 || img.height == 0 {
        return Err("render: empty raster".into());
    }
    let w = img.width as u16;
    let h = img.height as u16;
    let tiles = h.div_ceil(band_h(w)).max(1);
    if tiles > 16 {
        return Err(format!("render: {tiles} tiles exceeds 16"));
    }
    m.pix = img.to_straight();
    ss.page = pi as u16;
    ss.pages = n.min(u16::MAX as usize) as u16;
    ss.pgw = w;
    ss.pgh = h;
    ss.tiles = tiles;
    ss.tile_i = 0;
    emit_tile(m, ss);
    ss.stage = ST_WAIT_TEX;
    m.log(2, &format!("wordcraft: page {}/{} rendered ({}x{}, scale {:.2}, {} tile(s))", pi + 1, n, img.width, img.height, scale, tiles));
    Ok(())
}

fn handle(m: &mut Mem, ss: &mut St, kind: u16, req: u64, pl: &[u8]) -> Result<(), String> {
    match kind {
        1 => {
            // BOOT
            m.log(2, "wordcraft-stepcore: boot (WordCraft engine as a StepCore module)");
            ss.stage = ST_WAIT_SIZE;
            m.gfx_size(1);
        }
        20 => {}
        7 => {
            // IN_IO_OK
            match ss.stage {
                ST_WAIT_SIZE => {
                    if pl.len() < 8 {
                        return Err("gfx size reply short".into());
                    }
                    let w = u32::from_le_bytes([pl[0], pl[1], pl[2], pl[3]]).min(u16::MAX as u32) as u16;
                    let h = u32::from_le_bytes([pl[4], pl[5], pl[6], pl[7]]).min(u16::MAX as u32) as u16;
                    if w < 200 || h < 200 {
                        return Err(format!("viewport too small: {w}x{h}"));
                    }
                    ss.vw = w;
                    ss.vh = h;
                    m.log(2, &format!("wordcraft: viewport {w}x{h}, reading doc.docx"));
                    show_frame(m, ss, 0);
                    start_read(m, ss);
                }
                ST_WAIT_READ => {
                    if !pl.is_empty() {
                        m.doc.extend_from_slice(pl);
                        m.rd_off += pl.len() as u64;
                    }
                    if pl.len() < CHUNK as usize {
                        m.log(2, &format!("wordcraft: docx {} bytes, laying out", m.doc.len()));
                        start_render(m, ss, ss.page as usize)?;
                    } else {
                        let r = m.req();
                        let off = m.rd_off;
                        m.fs_read(r, "doc.docx", off, CHUNK);
                    }
                }
                ST_WAIT_TEX => {
                    if ss.tile_i + 1 < ss.tiles {
                        ss.tile_i += 1;
                        emit_tile(m, ss);
                    } else {
                        ss.stage = ST_SHOW;
                        show_frame(m, ss, 1);
                        m.log(2, &format!("wordcraft: page {}/{} on screen ({}x{})", ss.page + 1, ss.pages, ss.pgw, ss.pgh));
                    }
                }
                _ => {
                    m.log(3, "wordcraft: unexpected IO_OK");
                }
            }
        }
        8 => {
            // IN_IO_ERR
            let msg = String::from_utf8_lossy(pl);
            m.log(4, &format!("wordcraft: io error req={req}: {msg}"));
            m.exit(1);
        }
        3 => {
            // IN_KEY: code u32, mods u32
            if pl.len() >= 4 {
                let code = u32::from_le_bytes([pl[0], pl[1], pl[2], pl[3]]);
                if ss.stage == ST_SHOW {
                    match code {
                        0x6E | 0x1100_0007 => {
                            // 'n' / KEY_RIGHT
                            if (ss.page as usize) + 1 < ss.pages as usize {
                                start_render(m, ss, ss.page as usize + 1)?;
                            }
                        }
                        0x70 | 0x1100_0006 => {
                            // 'p' / KEY_LEFT
                            if ss.page > 0 {
                                start_render(m, ss, ss.page as usize - 1)?;
                            }
                        }
                        0x71 | 0x1B => {
                            // 'q' / ESC
                            m.log(2, "wordcraft: quit");
                            m.exit(0);
                        }
                        _ => {}
                    }
                }
            }
        }
        5 => {
            // IN_POINTER: event, buttons, x, y, dx, dy
            if pl.len() >= 20 {
                let ev = pl[0];
                let x = i32::from_le_bytes([pl[4], pl[5], pl[6], pl[7]]);
                let y = i32::from_le_bytes([pl[8], pl[9], pl[10], pl[11]]);
                let dy = i32::from_le_bytes([pl[16], pl[17], pl[18], pl[19]]);
                ss.px = x.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                ss.py = y.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                if ss.stage == ST_SHOW {
                    match ev {
                        1 | 3 => show_frame(m, ss, 1),
                        2 => {
                            let b = btn_rects(ss.vw);
                            if hit(b[0], x, y) {
                                go_page(m, ss, -1)?;
                            } else if hit(b[1], x, y) {
                                go_page(m, ss, 1)?;
                            } else if hit(b[2], x, y) {
                                m.log(2, "wordcraft: quit (button)");
                                m.exit(0);
                            } else {
                                show_frame(m, ss, 1);
                            }
                        }
                        4 => {
                            if dy > 0 {
                                go_page(m, ss, -1)?;
                            } else if dy < 0 {
                                go_page(m, ss, 1)?;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        2 => {}
        _ => {}
    }
    Ok(())
}

#[unsafe(no_mangle)]
pub extern "C" fn sc_in_buf() -> i32 {
    std::ptr::addr_of_mut!(IN_BUF) as *mut u8 as i32
}

#[unsafe(no_mangle)]
pub extern "C" fn sc_state_buf() -> i32 {
    std::ptr::addr_of_mut!(STATE_BUF) as *mut u8 as i32
}

#[unsafe(no_mangle)]
pub extern "C" fn step(in_len: i32, state_len: i32) -> i32 {
    let (il, sl) = (in_len.clamp(0, IN_CAP as i32) as usize, state_len.clamp(0, STATE_CAP as i32) as usize);
    let mut m = MEM.lock().unwrap_or_else(|e| e.into_inner());
    m.begin();
    // copy input frame out of IN_BUF (we never hold a reference to static mut)
    let mut frame = Vec::with_capacity(il);
    unsafe {
        let p = std::ptr::addr_of!(IN_BUF) as *const u8;
        frame.extend_from_slice(std::slice::from_raw_parts(p, il));
    }
    // state
    let mut sbytes = Vec::with_capacity(sl);
    unsafe {
        let p = std::ptr::addr_of!(STATE_BUF) as *const u8;
        sbytes.extend_from_slice(std::slice::from_raw_parts(p, sl));
    }
    let mut ss = St::load(&sbytes);
    let mut failed: Option<String> = None;
    if frame.len() >= 16 {
        let kind = u16::from_le_bytes([frame[0], frame[1]]);
        let req = u64::from_le_bytes([frame[4], frame[5], frame[6], frame[7], frame[8], frame[9], frame[10], frame[11]]);
        let plen = u32::from_le_bytes([frame[12], frame[13], frame[14], frame[15]]) as usize;
        let end = 16usize.saturating_add(plen).min(frame.len());
        let pl = &frame[16..end];
        if let Err(e) = handle(&mut m, &mut ss, kind, req, pl) {
            failed = Some(e);
        }
    }
    if let Some(e) = failed {
        m.begin();
        m.log(4, &format!("wordcraft: error: {e}"));
        m.log(4, "wordcraft: render failed, staying up");
        ss.stage = ST_SHOW;
    }
    let mut news = Vec::with_capacity(32);
    ss.save(&mut news);
    let (eff_len, _) = m.finish();
    let eff = std::mem::take(&mut m.eff);
    let nlen = news.len() as u32;
    static mut EFF_OUT: Vec<u8> = Vec::new();
    unsafe {
        let sp = std::ptr::addr_of_mut!(STATE_BUF) as *mut u8;
        std::ptr::copy_nonoverlapping(news.as_ptr(), sp, news.len());
        let eo = std::ptr::addr_of_mut!(EFF_OUT) as *mut Vec<u8>;
        (*eo) = eff;
        let rp = std::ptr::addr_of_mut!(RESULT) as *mut u32;
        *rp.add(0) = nlen;
        *rp.add(1) = (*eo).as_ptr() as u32;
        *rp.add(2) = eff_len as u32;
        *rp.add(3) = 0;
        rp as i32
    }
}
