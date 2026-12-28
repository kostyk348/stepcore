//! Zero-dependency PNG writer/reader for stored-deflate RGBA8 images.

pub(crate) fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + byte as u32) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

const fn crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

const CRC_TABLE: [u32; 256] = crc32_table();

pub(crate) fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        let idx = ((crc ^ b as u32) & 0xFF) as usize;
        crc = CRC_TABLE[idx] ^ (crc >> 8);
    }
    crc
}

#[allow(dead_code)]
pub(crate) fn crc32(data: &[u8]) -> u32 {
    crc32_update(0xFFFF_FFFF, data) ^ 0xFFFF_FFFF
}

const SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

fn push_chunk(out: &mut Vec<u8>, ty: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(ty);
    out.extend_from_slice(data);
    let mut crc = crc32_update(0xFFFF_FFFF, ty);
    crc = crc32_update(crc, data) ^ 0xFFFF_FFFF;
    out.extend_from_slice(&crc.to_be_bytes());
}

pub(crate) fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    // Walk/truncate/pad safely: never panic on mismatched input lengths.
    let row_payload = (width as u64).saturating_mul(4);
    let total = row_payload.saturating_mul(height as u64);
    let cap = total.saturating_add(height as u64).min(usize::MAX as u64) as usize;
    let mut filtered = Vec::with_capacity(cap);
    let mut consumed = 0usize;
    for _row in 0..height {
        filtered.push(0u8); // filter type 0 (None)
        let payload = row_payload.min(usize::MAX as u64) as usize;
        let mut n = 0usize;
        if consumed < rgba.len() {
            n = payload.min(rgba.len() - consumed);
            filtered.extend_from_slice(&rgba[consumed..consumed + n]);
            consumed += n;
        }
        for _ in n..payload {
            filtered.push(0);
        }
    }

    let mut out = Vec::new();
    out.extend_from_slice(&SIGNATURE);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // color type RGBA
    ihdr[10] = 0; // compression
    ihdr[11] = 0; // filter method
    ihdr[12] = 0; // interlace
    push_chunk(&mut out, b"IHDR", &ihdr);

    let mut idat = Vec::new();
    idat.extend_from_slice(&[0x78, 0x01]);
    let mut pos = 0usize;
    loop {
        let remain = filtered.len() - pos;
        let chunk_len = remain.min(65_535);
        let is_last = pos + chunk_len >= filtered.len();
        idat.push(if is_last { 1 } else { 0 });
        idat.extend_from_slice(&(chunk_len as u16).to_le_bytes());
        idat.extend_from_slice(&(!(chunk_len as u16)).to_le_bytes());
        idat.extend_from_slice(&filtered[pos..pos + chunk_len]);
        pos += chunk_len;
        if is_last {
            break;
        }
    }
    idat.extend_from_slice(&adler32(&filtered).to_be_bytes());
    push_chunk(&mut out, b"IDAT", &idat);

    push_chunk(&mut out, b"IEND", &[]);
    out
}

fn be_u32(b: &[u8], off: usize) -> Result<u32, String> {
    let s = b
        .get(off..off + 4)
        .ok_or_else(|| format!("png truncated at offset {}", off))?;
    Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

pub(crate) fn decode_png(png: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if png.len() < 8 || png[..8] != SIGNATURE {
        return Err("not a PNG: bad signature".to_string());
    }
    let mut pos = 8usize;
    let mut ihdr: Option<(u32, u32)> = None;
    let mut idat: Vec<u8> = Vec::new();
    let mut seen_iend = false;
    let mut seen_idat = false;
    while pos < png.len() {
        if pos + 12 > png.len() {
            return Err(format!("png truncated in chunk header at {}", pos));
        }
        let len = be_u32(png, pos)? as usize;
        let ty = &png[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start
            .checked_add(len)
            .ok_or_else(|| "png chunk length overflow".to_string())?;
        let crc_end = data_end
            .checked_add(4)
            .ok_or_else(|| "png chunk length overflow".to_string())?;
        if crc_end > png.len() {
            return Err(format!("png chunk truncated at offset {}", pos));
        }
        let data = &png[data_start..data_end];
        let stored_crc = be_u32(png, data_end)?;
        let mut crc = crc32_update(0xFFFF_FFFF, ty);
        crc = crc32_update(crc, data) ^ 0xFFFF_FFFF;
        if crc != stored_crc {
            return Err(format!(
                "png chunk {:?} crc mismatch: got {:08x}, want {:08x}",
                String::from_utf8_lossy(ty),
                stored_crc,
                crc
            ));
        }
        match ty {
            b"IHDR" => {
                if ihdr.is_some() {
                    return Err("png duplicate IHDR".to_string());
                }
                if data.len() != 13 {
                    return Err(format!("png IHDR must be 13 bytes, got {}", data.len()));
                }
                let w = be_u32(data, 0)?;
                let h = be_u32(data, 4)?;
                if w == 0 || h == 0 {
                    return Err("png zero dimensions".to_string());
                }
                if data[8] != 8 || data[9] != 6 {
                    return Err(format!(
                        "png must be 8-bit RGBA (got depth {} type {})",
                        data[8], data[9]
                    ));
                }
                if data[10] != 0 || data[11] != 0 || data[12] != 0 {
                    return Err("png unsupported compression/filter/interlace".to_string());
                }
                ihdr = Some((w, h));
            }
            b"IDAT" => {
                if ihdr.is_none() {
                    return Err("png IDAT before IHDR".to_string());
                }
                seen_idat = true;
                idat.extend_from_slice(data);
            }
            b"IEND" => {
                seen_iend = true;
            }
            _ => { /* ignore ancillary chunks */ }
        }
        pos = crc_end;
        if seen_iend {
            break;
        }
    }
    if !seen_iend {
        return Err("png missing IEND".to_string());
    }
    let (w, h) = ihdr.ok_or_else(|| "png missing IHDR".to_string())?;
    if !seen_idat {
        return Err("png missing IDAT".to_string());
    }

    // zlib header
    if idat.len() < 6 {
        return Err("png IDAT too short for zlib stream".to_string());
    }
    let cmf = idat[0];
    let flg = idat[1];
    if cmf & 0x0F != 8 || (cmf >> 4) > 7 {
        return Err("png zlib: invalid header".to_string());
    }
    if ((cmf as u16) << 8 | flg as u16) % 31 != 0 {
        return Err("png zlib: header checksum mismatch".to_string());
    }
    if flg & 0x20 != 0 {
        return Err("png zlib: preset dictionary unsupported".to_string());
    }
    let mut zpos = 2usize;
    let mut raw: Vec<u8> = Vec::new();
    loop {
        if zpos >= idat.len() {
            return Err("png zlib: truncated deflate block".to_string());
        }
        let hdr = idat[zpos];
        zpos += 1;
        let bfinal = hdr & 1;
        let btype = (hdr >> 1) & 3;
        if btype != 0 {
            return Err(format!(
                "png zlib: compressed deflate block type {} unsupported (stored blocks only)",
                btype
            ));
        }
        if zpos + 4 > idat.len() {
            return Err("png zlib: truncated stored block header".to_string());
        }
        let len = u16::from_le_bytes([idat[zpos], idat[zpos + 1]]) as usize;
        let nlen = u16::from_le_bytes([idat[zpos + 2], idat[zpos + 3]]);
        zpos += 4;
        if (len as u16) != !nlen {
            return Err("png zlib: stored block length check failed".to_string());
        }
        if zpos + len > idat.len() {
            return Err("png zlib: truncated stored block data".to_string());
        }
        raw.extend_from_slice(&idat[zpos..zpos + len]);
        zpos += len;
        if bfinal != 0 {
            break;
        }
    }
    if zpos + 4 != idat.len() {
        return Err("png zlib: unexpected trailing bytes after deflate stream".to_string());
    }
    let stored_adler = be_u32(&idat, zpos)?;
    let want = adler32(&raw);
    if stored_adler != want {
        return Err(format!(
            "png zlib: adler32 mismatch: got {:08x}, want {:08x}",
            stored_adler, want
        ));
    }

    let row_len = (w as u64) * 4;
    let expected = (row_len + 1).saturating_mul(h as u64);
    if raw.len() as u64 != expected {
        return Err(format!(
            "png image data size {} != expected {}",
            raw.len(),
            expected
        ));
    }
    let row_len = row_len as usize;
    let mut out = Vec::with_capacity(row_len * h as usize);
    let stride = row_len + 1;
    for row in 0..h as usize {
        let base = row * stride;
        let filter = raw[base];
        if filter != 0 {
            return Err(format!(
                "png unsupported filter type {} on row {}",
                filter, row
            ));
        }
        out.extend_from_slice(&raw[base + 1..base + 1 + row_len]);
    }
    Ok((w, h, out))
}
