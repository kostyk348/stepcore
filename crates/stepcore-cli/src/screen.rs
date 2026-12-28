//! Minimal ANSI/terminal screen model for rendering console-app output
//! (kilo, 2048) into a text snapshot inside the headless host.

pub struct Screen {
    cols: usize,
    rows: usize,
    cells: Vec<char>,
    pub col: usize,
    pub row: usize,
}

impl Screen {
    pub fn new(cols: usize, rows: usize) -> Screen {
        Screen {
            cols,
            rows,
            cells: vec![' '; cols * rows],
            col: 0,
            row: 0,
        }
    }

    fn put(&mut self, c: char) {
        if self.col >= self.cols {
            self.col = 0;
            self.newline();
        }
        let idx = self.row * self.cols + self.col;
        self.cells[idx] = c;
        self.col += 1;
    }

    fn newline(&mut self) {
        self.col = 0;
        if self.row + 1 >= self.rows {
            self.cells.drain(0..self.cols);
            self.cells.extend(std::iter::repeat(' ').take(self.cols));
            self.row = self.rows - 1;
        } else {
            self.row += 1;
        }
    }

    fn clear_from_cursor(&mut self) {
        for r in self.row..self.rows {
            let start = if r == self.row { self.col } else { 0 };
            for c in start..self.cols {
                self.cells[r * self.cols + c] = ' ';
            }
        }
    }

    fn clear_line(&mut self, mode: u32) {
        let r = self.row;
        let (from, to) = match mode {
            1 => (0, (self.col + 1).min(self.cols)),
            2 => (0, self.cols),
            _ => (self.col.min(self.cols), self.cols),
        };
        for c in from..to {
            self.cells[r * self.cols + c] = ' ';
        }
    }

    fn clamp(&mut self) {
        if self.col >= self.cols {
            self.col = self.cols.saturating_sub(1);
        }
        if self.row >= self.rows {
            self.row = self.rows.saturating_sub(1);
        }
    }

    fn handle_csi(&mut self, params: &[u8], final_byte: u8) {
        let s = String::from_utf8_lossy(params);
        let s = s.trim_start_matches('?').trim_start_matches('>');
        let nums: Vec<u32> = if s.is_empty() {
            Vec::new()
        } else {
            s.split(';')
                .map(|p| p.parse::<u32>().unwrap_or(0))
                .collect()
        };
        let n1 = nums.first().copied().unwrap_or(0);
        match final_byte {
            b'H' | b'f' => {
                let r = nums.first().copied().unwrap_or(1).max(1) as usize - 1;
                let c = nums.get(1).copied().unwrap_or(1).max(1) as usize - 1;
                self.row = r.min(self.rows - 1);
                self.col = c.min(self.cols - 1);
            }
            b'A' => {
                let n = n1.max(1) as usize;
                self.row = self.row.saturating_sub(n);
            }
            b'B' => {
                let n = n1.max(1) as usize;
                self.row = (self.row + n).min(self.rows - 1);
            }
            b'C' => {
                let n = n1.max(1) as usize;
                self.col = (self.col + n).min(self.cols - 1);
            }
            b'D' => {
                let n = n1.max(1) as usize;
                self.col = self.col.saturating_sub(n);
            }
            b'G' => {
                let c = (n1.max(1) as usize - 1).min(self.cols - 1);
                self.col = c;
            }
            b'd' => {
                let r = (n1.max(1) as usize - 1).min(self.rows - 1);
                self.row = r;
            }
            b'J' => match n1 {
                2 | 3 => {
                    for c in self.cells.iter_mut() {
                        *c = ' ';
                    }
                }
                1 => {
                    for r in 0..self.row {
                        for c in 0..self.cols {
                            self.cells[r * self.cols + c] = ' ';
                        }
                    }
                    self.clear_line(1);
                }
                _ => self.clear_from_cursor(),
            },
            b'K' => self.clear_line(n1),
            b'X' => {
                let n = n1.max(1) as usize;
                for c in self.col..(self.col + n).min(self.cols) {
                    self.cells[self.row * self.cols + c] = ' ';
                }
            }
            _ => {}
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            match b {
                0x1b => {
                    // ESC
                    if i + 1 >= bytes.len() {
                        break;
                    }
                    match bytes[i + 1] {
                        b'[' => {
                            // CSI: params 0x30-0x3f, intermediates 0x20-0x2f, final 0x40-0x7e
                            let mut j = i + 2;
                            let pstart = j;
                            while j < bytes.len() && (0x20..=0x3f).contains(&bytes[j]) {
                                j += 1;
                            }
                            if j < bytes.len() && (0x40..=0x7e).contains(&bytes[j]) {
                                self.handle_csi(&bytes[pstart..j], bytes[j]);
                                i = j + 1;
                            } else {
                                i = j;
                            }
                        }
                        b']' => {
                            // OSC: skip until BEL or ST
                            let mut j = i + 2;
                            while j < bytes.len() {
                                if bytes[j] == 0x07 {
                                    j += 1;
                                    break;
                                }
                                if bytes[j] == 0x1b && j + 1 < bytes.len() && bytes[j + 1] == b'\\'
                                {
                                    j += 2;
                                    break;
                                }
                                j += 1;
                            }
                            i = j;
                        }
                        b'(' | b')' | b'*' | b'+' => {
                            // charset designation: skip one more byte
                            i = (i + 3).min(bytes.len());
                        }
                        _ => {
                            i += 2;
                        }
                    }
                }
                b'\r' => {
                    self.col = 0;
                    i += 1;
                }
                b'\n' => {
                    self.newline();
                    i += 1;
                }
                0x08 => {
                    self.col = self.col.saturating_sub(1);
                    i += 1;
                }
                b'\t' => {
                    let next = (self.col / 8 + 1) * 8;
                    self.col = next.min(self.cols - 1);
                    i += 1;
                }
                0x07 | 0x00 => {
                    i += 1;
                }
                0x0b | 0x0c => {
                    self.newline();
                    i += 1;
                }
                _ if b < 0x20 => {
                    i += 1;
                }
                _ => {
                    // UTF-8 char
                    let len = if b < 0x80 {
                        1
                    } else if b >> 5 == 0b110 {
                        2
                    } else if b >> 4 == 0b1110 {
                        3
                    } else if b >> 3 == 0b11110 {
                        4
                    } else {
                        1
                    };
                    let end = (i + len).min(bytes.len());
                    match std::str::from_utf8(&bytes[i..end]) {
                        Ok(s) => {
                            for ch in s.chars() {
                                self.put(ch);
                            }
                            i = end;
                        }
                        Err(_) => {
                            self.put('?');
                            i += 1;
                        }
                    }
                }
            }
        }
        self.clamp();
    }

    pub fn snapshot(&self) -> String {
        let mut lines = Vec::new();
        for r in 0..self.rows {
            let line: String = self.cells[r * self.cols..(r + 1) * self.cols]
                .iter()
                .collect::<String>();
            lines.push(line.trim_end().to_string());
        }
        while lines.last().map(|l| l.is_empty()).unwrap_or(false) {
            lines.pop();
        }
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_and_text() {
        let mut s = Screen::new(20, 5);
        s.feed(b"hello");
        assert_eq!(s.snapshot(), "hello");
        s.feed(b"\x1b[2;3Hhi");
        assert_eq!(s.snapshot(), "hello\n  hi");
    }

    #[test]
    fn clear_and_colors() {
        let mut s = Screen::new(10, 3);
        s.feed(b"\x1b[31mred\x1b[m ok");
        assert_eq!(s.snapshot(), "red ok");
        s.feed(b"\r\x1b[2Jnew");
        assert_eq!(s.snapshot(), "new");
    }

    #[test]
    fn scrolls() {
        let mut s = Screen::new(10, 2);
        s.feed(b"one\ntwo\nthree");
        assert_eq!(s.snapshot(), "two\nthree");
    }
}
