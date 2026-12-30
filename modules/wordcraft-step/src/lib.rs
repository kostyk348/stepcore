//! WordCraft as a StepCore step-core module (issue #7, ADR 0005).
//!
//! Takes the real WordCraft engine (`wordcraft-docx` -> `wordcraft-layout` ->
//! `wordcraft-render`, the same crates the desktop app uses) and turns it into
//! a portable `wasm32` module with the StepCore ABI: no imports, no host
//! besides `GFX` + the sandboxed `FS`, `step()` driven, effects out.
//!
//! Protocol (all little-endian):
//!   BOOT -> EFF_GFX_SIZE(req 1)
//!   IN_IO_OK(vw,vh) -> EFF_FS_READ("doc.docx", off, 60000) in chunks until EOF
//!   doc complete -> layout -> render_page(page 0, scale fitted to viewport and
//!     to ~200k pixels = one effect) -> EFF_GFX_CREATE_TEXTURE(handle 1)
//!   IN_IO_OK(tex) -> EFF_GFX_FRAME[CLEAR, SPRITE(1), PRESENT] + LOG
//!   IN_KEY: n/right next page, p/left previous, q/esc exit.
//!
//! State (0..32 bytes): stage u8, page u16, pages u16, vw u16, vh u16, pgw u16,
//! pgh u16. Everything else (doc bytes, pixels) is session memory.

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
        St { stage: b.first().copied().unwrap_or(0), page: g(2), pages: g(4), vw: g(6), vh: g(8), pgw: g(10), pgh: g(12), tiles: g(14), tile_i: g(16) }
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
    fn create_texture(&mut self, req: u64, handle: u32, w: u16, h: u16, rgba: &[u8]) {
        let mut p = Vec::with_capacity(12 + rgba.len());
        p.extend_from_slice(&handle.to_le_bytes());
        p.extend_from_slice(&w.to_le_bytes());
        p.extend_from_slice(&h.to_le_bytes());
        p.push(1); // RGBA8
        p.extend_from_slice(&[0, 0, 0]);
        p.extend_from_slice(rgba);
        self.frame(18, req, &p);
    }
    fn gfx_sprite_frame(&mut self, ss: &St) {
        let (vw, vh, pw, ph) = (ss.vw, ss.vh, ss.pgw, ss.pgh);
        let x = ((vw as i32 - pw as i32).max(0)) / 2;
        let y = ((vh as i32 - ph as i32).max(0)) / 2;
        let bh = band_h(pw);
        let n = ss.tiles;
        let mut fr = Vec::new();
        fr.extend_from_slice(&(2u32 + n as u32).to_le_bytes()); // CLEAR + n sprites + PRESENT
        // CLEAR to a dark desk colour
        fr.extend_from_slice(&1u16.to_le_bytes());
        fr.extend_from_slice(&0u16.to_le_bytes());
        fr.extend_from_slice(&4u32.to_le_bytes());
        fr.extend_from_slice(&[36, 38, 46, 255]);
        for i in 0..n {
            let y0 = (i as i32) * (bh as i32);
            let rows = ((ph as i32) - y0).min(bh as i32);
            let mut sp = Vec::with_capacity(44);
            sp.extend_from_slice(&(1 + i as u32).to_le_bytes()); // tex handle
            for v in [0i32, 0, pw as i32, rows] {
                sp.extend_from_slice(&v.to_le_bytes()); // src x,y,w,h
            }
            for v in [x, y + y0, pw as i32, rows] {
                sp.extend_from_slice(&v.to_le_bytes()); // dst x,y,w,h
            }
            sp.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // tint
            sp.extend_from_slice(&0u32.to_le_bytes()); // flags
            fr.extend_from_slice(&3u16.to_le_bytes());
            fr.extend_from_slice(&0u16.to_le_bytes());
            fr.extend_from_slice(&(sp.len() as u32).to_le_bytes());
            fr.extend_from_slice(&sp);
        }
        // PRESENT
        fr.extend_from_slice(&5u16.to_le_bytes());
        fr.extend_from_slice(&0u16.to_le_bytes());
        fr.extend_from_slice(&0u32.to_le_bytes());
        self.frame(15, 0, &fr);
    }
    fn finish(&mut self) -> (usize, usize) {
        let n = self.eff_n;
        self.eff[0..4].copy_from_slice(&n.to_le_bytes());
        (self.eff.len(), n as usize)
    }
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
    let avail_w = (ss.vw as f32 - 24.0).max(64.0);
    let avail_h = (ss.vh as f32 - 24.0).max(64.0);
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
                        m.gfx_sprite_frame(ss);
                        m.log(2, &format!("wordcraft: page {}/{} on screen ({}x{})", ss.page + 1, ss.pages, ss.pgw, ss.pgh));
                        ss.stage = ST_SHOW;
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
